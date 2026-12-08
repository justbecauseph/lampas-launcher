import * as fs from "node:fs";
import * as path from "node:path";
import { ConfigManager } from "./config";
import { ModPolicyError } from "./ipc-boundary";
import { LauncherLogger } from "./logger";
import { OperationCoordinator } from "./operations";
import {
  assertResourcePackArchive,
  gameResourcePackFormat,
  isResourcePackSelected,
  readSelectedResourcePacks,
  resourcePackCompatibility,
  setResourcePackSelected,
} from "./resource-packs";
import type {
  CustomClientMod,
  CustomResourcePack,
  CustomShaderPack,
  ResourcePackEntry,
  ResourcePackListing,
} from "./types";

import {
  checkPhysicalAncestrySync,
  resolveAndContainPath,
} from "./path-policy";

interface ImportKind {
  extension: ".jar" | ".zip";
  /** Plural noun used in user-facing errors, e.g. "client mods". */
  plural: string;
  /** Singular noun used in user-facing errors, e.g. "client mod". */
  singular: string;
  /** Capitalized noun for "file not found" errors. */
  label: string;
  backupPrefix: string;
  logTag: string;
}

const MOD_IMPORT: ImportKind = {
  extension: ".jar",
  plural: "client mods",
  singular: "client mod",
  label: "Mod",
  backupPrefix: ".mod-backup",
  logTag: "Client Mods",
};

const SHADER_IMPORT: ImportKind = {
  extension: ".zip",
  plural: "shader packs",
  singular: "shader pack",
  label: "Shader pack",
  backupPrefix: ".shader-backup",
  logTag: "Shader Packs",
};

const RESOURCE_PACK_IMPORT: ImportKind = {
  extension: ".zip",
  plural: "resource packs",
  singular: "resource pack",
  label: "Resource pack",
  backupPrefix: ".resourcepack-backup",
  logTag: "Resource Packs",
};

function assertImportableFile(sourcePath: string, kind: ImportKind): void {
  if (
    !path.isAbsolute(sourcePath) ||
    path.extname(sourcePath).toLowerCase() !== kind.extension
  ) {
    throw new Error(
      `Only local ${kind.extension} files can be added as ${kind.plural}.`,
    );
  }
  if (!fs.existsSync(sourcePath) || !fs.statSync(sourcePath).isFile()) {
    throw new Error(`${kind.label} file not found: ${sourcePath}`);
  }
  if (fs.lstatSync(sourcePath).isSymbolicLink()) {
    throw new Error(`Cannot import symbolic link as ${kind.singular}.`);
  }

  // Check intermediate parents for symlink or junction
  let current = path.dirname(path.resolve(sourcePath));
  const root = path.parse(current).root;
  while (current && current !== root) {
    if (fs.existsSync(current)) {
      const lstat = fs.lstatSync(current);
      if (lstat.isSymbolicLink()) {
        throw new Error(
          `Cannot import from symbolic link or junction path: ${sourcePath}`,
        );
      }
    }
    const parent = path.dirname(current);
    if (parent === current) break;
    current = parent;
  }
}

/**
 * Copies an approved local file into place through an exclusive, randomly
 * named staging file. An existing destination is backed up first and
 * restored if promotion fails.
 */
function promoteImport(
  sourcePath: string,
  dir: string,
  destination: string,
  filename: string,
  kind: ImportKind,
): void {
  // Safe exclusive staging with unpredictable random temporary name
  const tempPath = path.join(
    dir,
    `.importing-${Date.now()}-${Math.random().toString(16).slice(2)}${kind.extension}`,
  );

  let backupPath: string | null = null;
  try {
    fs.copyFileSync(sourcePath, tempPath, fs.constants.COPYFILE_EXCL);
    const tempStat = fs.lstatSync(tempPath);
    if (tempStat.isSymbolicLink()) {
      throw new Error("Temporary import staging resolved to a symbolic link.");
    }

    // If destination exists, create a recoverable backup before promotion
    if (fs.existsSync(destination)) {
      backupPath = path.join(
        dir,
        `${kind.backupPrefix}-${Date.now()}-${Math.random().toString(16).slice(2)}.bak`,
      );
      fs.renameSync(destination, backupPath);
    }

    try {
      fs.renameSync(tempPath, destination);
    } catch (renameErr) {
      // Promotion failed: rollback original file from backup!
      if (backupPath && fs.existsSync(backupPath)) {
        const activeBackup = backupPath;
        try {
          fs.renameSync(activeBackup, destination);
          backupPath = null;
        } catch (rollbackErr: any) {
          LauncherLogger.error(
            `[${kind.logTag}] Critical: automatic rollback failed for '${filename}'. Original preserved at '${activeBackup}': ${rollbackErr.message}`,
          );
          throw new Error(
            `Failed to replace ${kind.singular} '${filename}' and automatic rollback failed. The original is preserved at '${path.basename(activeBackup)}'.`,
          );
        }
      }
      throw renameErr;
    }

    // Promotion succeeded: remove the backup cleanly
    if (backupPath && fs.existsSync(backupPath)) {
      try {
        fs.unlinkSync(backupPath);
        backupPath = null;
      } catch {}
    }
  } catch (importErr: any) {
    if (fs.existsSync(tempPath)) {
      try {
        fs.unlinkSync(tempPath);
      } catch {}
    }
    throw importErr;
  }
}

/** Removes files a failed import call created, so they are not left untracked. */
function removeFailedImports(created: string[], kind: ImportKind): void {
  for (const target of created) {
    try {
      fs.rmSync(target, { force: true });
    } catch (rollbackErr: any) {
      LauncherLogger.error(
        `[${kind.logTag}] Could not remove '${path.basename(target)}' after a failed import: ${rollbackErr.message}`,
      );
    }
  }
}

function modPath(gameDir: string, filename: string, enabled: boolean): string {
  if (
    filename !== path.basename(filename) ||
    path.extname(filename).toLowerCase() !== ".jar"
  ) {
    throw new Error("Invalid local mod filename.");
  }
  const relPath = path.join(
    "mods",
    enabled ? filename : `${filename}.disabled`,
  );
  return resolveAndContainPath(gameDir, relPath);
}

/** A ZIP local file header starts with "PK". */
function assertZipArchive(sourcePath: string, singular: string): void {
  const fd = fs.openSync(sourcePath, "r");
  try {
    const header = Buffer.alloc(4);
    const read = fs.readSync(fd, header, 0, 4, 0);
    if (read < 4 || header.readUInt32LE(0) !== 0x04034b50) {
      throw new Error(
        `${path.basename(sourcePath)} is not a valid ${singular} (.zip) archive.`,
      );
    }
  } finally {
    fs.closeSync(fd);
  }
}

type ArchiveConfigKey = "customShaderPacks" | "customResourcePacks";

interface ArchivePackKind extends ImportKind {
  /** Folder under the game directory, e.g. "shaderpacks". */
  folder: string;
  configKey: ArchiveConfigKey;
  /** Extra content checks after the ZIP header check. */
  verify?: (sourcePath: string) => void;
  /** Lowercased filenames in `folder` the pack itself owns. */
  reserved?: (gameDir: string) => Set<string>;
}

interface ArchivePack {
  filename: string;
  addedAt: string;
  size: number;
}

/**
 * Local .zip packs the player adds themselves, tracked in one config list.
 * They are never touched by pack synchronization, which only removes files
 * it installed.
 */
class ArchivePackStore {
  constructor(private readonly kind: ArchivePackKind) {}

  private busyMessage(): string {
    return `Cannot modify ${this.kind.plural} while an operation or Minecraft is running.`;
  }

  packPath(gameDir: string, filename: string): string {
    if (
      filename !== path.basename(filename) ||
      path.extname(filename).toLowerCase() !== ".zip"
    ) {
      throw new Error(`Invalid ${this.kind.singular} filename.`);
    }
    return resolveAndContainPath(
      gameDir,
      path.join(this.kind.folder, filename),
    );
  }

  list(): ArchivePack[] {
    return ConfigManager.get()[this.kind.configKey] || [];
  }

  add(sourcePaths: string[]): ArchivePack[] {
    const kind = this.kind;
    OperationCoordinator.assertCanMutate(this.busyMessage());
    const config = ConfigManager.get();
    const packDir = resolveAndContainPath(config.gameDir, kind.folder);
    if (!fs.existsSync(packDir)) {
      fs.mkdirSync(packDir, { recursive: true });
    }
    checkPhysicalAncestrySync(config.gameDir, packDir, {
      enforceOwnership: true,
      disallowSymlinks: true,
    });

    const packs = [...(config[kind.configKey] || [])];
    const reserved = kind.reserved?.(config.gameDir) ?? new Set<string>();

    // Validate every selected file before copying any, so a rejected file
    // leaves no earlier file behind in the folder.
    const selected = sourcePaths.map((sourcePath) => {
      assertImportableFile(sourcePath, kind);
      assertZipArchive(sourcePath, kind.singular);
      kind.verify?.(sourcePath);
      const filename = path.basename(sourcePath);
      if (reserved.has(filename.toLowerCase())) {
        throw new Error(
          `${filename} has the same name as one of the server's ${kind.plural}. Rename it and try again.`,
        );
      }
      const existing = packs.find(
        (pack) => pack.filename.toLowerCase() === filename.toLowerCase(),
      );
      const destination = this.packPath(config.gameDir, filename);
      checkPhysicalAncestrySync(config.gameDir, destination, {
        enforceOwnership: true,
        disallowSymlinks: true,
      });

      const destinationExisted = fs.existsSync(destination);
      if (destinationExisted) {
        const destStat = fs.lstatSync(destination);
        if (!destStat.isFile() || destStat.isSymbolicLink()) {
          throw new Error(
            `Cannot overwrite symbolic link or special file at destination ${kind.singular}: ${filename}`,
          );
        }
        if (
          !existing &&
          path.resolve(sourcePath) !== path.resolve(destination)
        ) {
          throw new Error(
            `${filename} already exists in the ${kind.folder} folder and is not a launcher-managed local ${kind.singular}.`,
          );
        }
      }
      return { sourcePath, filename, destination, destinationExisted };
    });

    const created: string[] = [];
    try {
      for (const file of selected) {
        if (!file.destinationExisted) created.push(file.destination);
        promoteImport(
          file.sourcePath,
          packDir,
          file.destination,
          file.filename,
          kind,
        );
      }

      // Config entries change only after every copy has succeeded.
      for (const { filename, destination } of selected) {
        const existing = packs.find(
          (pack) => pack.filename.toLowerCase() === filename.toLowerCase(),
        );
        const size = fs.statSync(destination).size;
        if (existing) {
          // The copy on disk now has the new file's letter case.
          existing.filename = filename;
          existing.addedAt = new Date().toISOString();
          existing.size = size;
          LauncherLogger.info(
            `[${kind.logTag}] Replaced ${kind.singular}: ${filename} (${(size / 1024).toFixed(1)} KB)`,
          );
        } else {
          packs.push({ filename, addedAt: new Date().toISOString(), size });
          LauncherLogger.info(
            `[${kind.logTag}] Added ${kind.singular}: ${filename} (${(size / 1024).toFixed(1)} KB)`,
          );
        }
      }

      ConfigManager.set({ [kind.configKey]: packs });
    } catch (err) {
      removeFailedImports(created, kind);
      throw err;
    }
    return packs;
  }

  remove(filename: string): ArchivePack[] {
    const kind = this.kind;
    OperationCoordinator.assertCanMutate(this.busyMessage());
    const config = ConfigManager.get();
    const packs = [...(config[kind.configKey] || [])];
    if (!packs.some((pack) => pack.filename === filename)) {
      throw new Error(`Unknown local ${kind.singular}: ${filename}`);
    }
    const target = this.packPath(config.gameDir, filename);
    checkPhysicalAncestrySync(config.gameDir, target, {
      enforceOwnership: true,
      disallowSymlinks: true,
    });
    fs.rmSync(target, { force: true });
    LauncherLogger.info(
      `[${kind.logTag}] Removed ${kind.singular}: ${filename}`,
    );
    const updated = packs.filter((pack) => pack.filename !== filename);
    ConfigManager.set({ [kind.configKey]: updated });
    return updated;
  }
}

const shaderPacks = new ArchivePackStore({
  ...SHADER_IMPORT,
  folder: "shaderpacks",
  configKey: "customShaderPacks",
});

/**
 * Local shader packs (Iris/OptiFine .zip files) the player adds themselves.
 * They live in shaderpacks/ and are never touched by pack synchronization,
 * which only removes files it installed.
 */
export class ShaderPackManager {
  static list(): CustomShaderPack[] {
    return shaderPacks.list();
  }

  static add(sourcePaths: string[]): CustomShaderPack[] {
    return shaderPacks.add(sourcePaths);
  }

  static remove(filename: string): CustomShaderPack[] {
    return shaderPacks.remove(filename);
  }
}

interface ServerResourcePack {
  id: string;
  filename: string;
}

function readJsonFile(file: string): any {
  try {
    if (!fs.existsSync(file)) return null;
    return JSON.parse(fs.readFileSync(file, "utf-8"));
  } catch {
    return null;
  }
}

/** The server's required resource packs, from the installed release. */
function readServerResourcePacks(gameDir: string): ServerResourcePack[] {
  const release = readJsonFile(path.join(gameDir, ".lampas", "release.json"));
  const list = release?.launch?.requiredResourcePacks;
  if (!Array.isArray(list)) return [];
  const packs: ServerResourcePack[] = [];
  for (const item of list) {
    if (
      item &&
      typeof item.filename === "string" &&
      item.filename === path.basename(item.filename) &&
      item.filename.length > 0
    ) {
      packs.push({
        id: typeof item.id === "string" ? item.id : item.filename,
        filename: item.filename,
      });
    }
  }
  return packs;
}

/** Lowercased filenames in resourcepacks/ that the pack installs or owns. */
function serverOwnedResourcePackNames(gameDir: string): Set<string> {
  const names = new Set(
    readServerResourcePacks(gameDir).map((p) => p.filename.toLowerCase()),
  );
  const state = readJsonFile(
    path.join(gameDir, ".lampas", "installation.json"),
  );
  if (Array.isArray(state?.managedResourcePacks)) {
    for (const name of state.managedResourcePacks) {
      if (typeof name === "string") {
        names.add(path.basename(name.replace(/^file\//, "")).toLowerCase());
      }
    }
  }
  if (state?.files && typeof state.files === "object") {
    for (const rel of Object.keys(state.files)) {
      const normalized = rel.replace(/\\/g, "/");
      if (normalized.toLowerCase().startsWith("resourcepacks/")) {
        names.add(path.posix.basename(normalized).toLowerCase());
      }
    }
  }
  return names;
}

const resourcePacks = new ArchivePackStore({
  ...RESOURCE_PACK_IMPORT,
  folder: "resourcepacks",
  configKey: "customResourcePacks",
  verify: assertResourcePackArchive,
  reserved: serverOwnedResourcePackNames,
});

/**
 * The Resource packs tab: the server's required packs, which sync keeps
 * turned on, and .zip packs the player adds to resourcepacks/, which they
 * can turn on or off in the game options (options.txt).
 */
export class ResourcePackManager {
  /** The player's packs, minus any a release now ships under the same name. */
  private static playerPacks(gameDir: string): CustomResourcePack[] {
    const owned = serverOwnedResourcePackNames(gameDir);
    return (resourcePacks.list() as CustomResourcePack[]).filter(
      (pack) => !owned.has(pack.filename.toLowerCase()),
    );
  }

  private static requirePlayerPack(gameDir: string, filename: string): void {
    if (resourcePacks.list().some((pack) => pack.filename === filename)) {
      if (serverOwnedResourcePackNames(gameDir).has(filename.toLowerCase())) {
        throw new Error(
          `${filename} is now one of the server's resource packs, so the launcher manages it.`,
        );
      }
      return;
    }
    throw new Error(`Unknown local resource pack: ${filename}`);
  }

  private static gameFormat(gameDir: string) {
    const release = readJsonFile(path.join(gameDir, ".lampas", "release.json"));
    return gameResourcePackFormat(
      typeof release?.minecraft === "string" ? release.minecraft : undefined,
    );
  }

  private static select(
    gameDir: string,
    filename: string,
    enabled: boolean,
  ): void {
    const compatibility = enabled
      ? resourcePackCompatibility(
          resourcePacks.packPath(gameDir, filename),
          this.gameFormat(gameDir),
        )
      : "unknown";
    setResourcePackSelected(gameDir, filename, enabled, {
      keepOnTop: readServerResourcePacks(gameDir).map((p) => p.filename),
      incompatible: compatibility === "old" || compatibility === "new",
    });
  }

  static list(message?: string): ResourcePackListing {
    const gameDir = ConfigManager.get().gameDir;
    let selected: string[] | null = null;
    let gameOptionsExist = false;
    try {
      gameOptionsExist = fs.existsSync(path.join(gameDir, "options.txt"));
      selected = readSelectedResourcePacks(gameDir);
    } catch (err: any) {
      LauncherLogger.warn(
        `[Resource Packs] Couldn't read options.txt: ${err?.message || err}`,
      );
    }
    const isOn = (filename: string) =>
      selected ? isResourcePackSelected(selected, filename) : false;
    const fileSize = (filename: string): number | undefined => {
      try {
        const stat = fs.statSync(resourcePacks.packPath(gameDir, filename));
        return stat.isFile() ? stat.size : undefined;
      } catch {
        return undefined;
      }
    };
    const game = this.gameFormat(gameDir);

    const entries: ResourcePackEntry[] = [];
    for (const pack of readServerResourcePacks(gameDir)) {
      const size = fileSize(pack.filename);
      entries.push({
        filename: pack.filename,
        id: pack.id,
        source: "pack",
        enabled: isOn(pack.filename),
        installed: size !== undefined,
        size,
      });
    }
    for (const pack of this.playerPacks(gameDir)) {
      const size = fileSize(pack.filename);
      entries.push({
        filename: pack.filename,
        source: "custom",
        enabled: isOn(pack.filename),
        installed: size !== undefined,
        size: size ?? pack.size,
        compatibility:
          size === undefined
            ? "unknown"
            : resourcePackCompatibility(
                resourcePacks.packPath(gameDir, pack.filename),
                game,
              ),
      });
    }
    const listing: ResourcePackListing = {
      packs: entries,
      optionsReadable: selected !== null,
      gameOptionsExist,
    };
    if (message) listing.message = message;
    return listing;
  }

  /**
   * Copies the packs in and turns each one on. A pack that can't be turned
   * on (no game options yet, an unreadable list) stays added, and the
   * listing's message says why.
   */
  static add(sourcePaths: string[]): ResourcePackListing {
    const gameDir = ConfigManager.get().gameDir;
    const before = new Map(
      (resourcePacks.list() as CustomResourcePack[]).map((p) => [
        p.filename.toLowerCase(),
        p.filename,
      ]),
    );
    resourcePacks.add(sourcePaths);

    let message: string | undefined;
    for (const filename of sourcePaths.map((p) => path.basename(p))) {
      try {
        // A pack re-added under another letter case has a new options id.
        const previous = before.get(filename.toLowerCase());
        if (previous && previous !== filename) {
          setResourcePackSelected(gameDir, previous, false);
        }
        this.select(gameDir, filename, true);
      } catch (err: any) {
        message = err?.message || String(err);
        LauncherLogger.warn(
          `[Resource Packs] Added ${filename} but couldn't turn it on: ${message}`,
        );
      }
    }
    return this.list(message);
  }

  static setEnabled(filename: string, enabled: boolean): ResourcePackListing {
    OperationCoordinator.assertCanMutate(
      "Cannot modify resource packs while an operation or Minecraft is running.",
    );
    const gameDir = ConfigManager.get().gameDir;
    this.requirePlayerPack(gameDir, filename);
    this.select(gameDir, filename, enabled);
    LauncherLogger.info(
      `[Resource Packs] ${enabled ? "Turned on" : "Turned off"} resource pack: ${filename}`,
    );
    return this.list();
  }

  static remove(filename: string): ResourcePackListing {
    const gameDir = ConfigManager.get().gameDir;
    this.requirePlayerPack(gameDir, filename);
    resourcePacks.remove(filename);
    try {
      setResourcePackSelected(gameDir, filename, false);
    } catch (err: any) {
      // Minecraft drops a selected pack whose file is gone on its own.
      LauncherLogger.warn(
        `[Resource Packs] Removed ${filename} but couldn't update options.txt: ${err?.message || err}`,
      );
    }
    return this.list();
  }
}

export class ClientModManager {
  static list(): CustomClientMod[] {
    return ConfigManager.get().customClientMods || [];
  }

  static add(sourcePaths: string[]): CustomClientMod[] {
    OperationCoordinator.assertCanMutate(
      "Cannot modify client mods while an operation or Minecraft is running.",
    );
    const config = ConfigManager.get();
    const modsDir = resolveAndContainPath(config.gameDir, "mods");
    if (!fs.existsSync(modsDir)) {
      fs.mkdirSync(modsDir, { recursive: true });
    }
    checkPhysicalAncestrySync(config.gameDir, modsDir, {
      enforceOwnership: true,
      disallowSymlinks: true,
    });

    const mods = [...(config.customClientMods || [])];

    // Validate every selected file before copying any, so a rejected file
    // leaves no earlier file behind in mods/.
    const selected = sourcePaths.map((sourcePath) => {
      assertImportableFile(sourcePath, MOD_IMPORT);
      const filename = path.basename(sourcePath);
      const existing = mods.find(
        (mod) => mod.filename.toLowerCase() === filename.toLowerCase(),
      );
      const destination = modPath(config.gameDir, filename, true);
      checkPhysicalAncestrySync(config.gameDir, destination, {
        enforceOwnership: true,
        disallowSymlinks: true,
      });

      const destinationExisted = fs.existsSync(destination);
      if (destinationExisted) {
        const destStat = fs.lstatSync(destination);
        if (
          destStat.isSymbolicLink() ||
          destStat.isFIFO() ||
          destStat.isSocket() ||
          destStat.isCharacterDevice() ||
          destStat.isBlockDevice()
        ) {
          throw new Error(
            `Cannot overwrite symbolic link or special file at destination mod: ${filename}`,
          );
        }
        if (
          !existing &&
          path.resolve(sourcePath) !== path.resolve(destination)
        ) {
          throw new ModPolicyError(
            `${filename} already exists in the mods folder and is not a launcher-managed local mod.`,
          );
        }
      }
      return { sourcePath, filename, destination, destinationExisted };
    });

    let created: string[] = [];
    try {
      for (const file of selected) {
        if (!file.destinationExisted) created.push(file.destination);
        promoteImport(
          file.sourcePath,
          modsDir,
          file.destination,
          file.filename,
          MOD_IMPORT,
        );
      }

      // Config entries and disabled copies change only after every copy has
      // succeeded. A deleted disabled copy leaves the new enabled file as the
      // mod's only file, so a rollback keeps that file.
      for (const { filename, destination } of selected) {
        const existing = mods.find(
          (mod) => mod.filename.toLowerCase() === filename.toLowerCase(),
        );
        if (existing) {
          const disabledPath = modPath(config.gameDir, filename, false);
          if (fs.existsSync(disabledPath)) {
            fs.rmSync(disabledPath, { force: true });
            created = created.filter((target) => target !== destination);
          }
          existing.enabled = true;
          existing.addedAt = new Date().toISOString();
          existing.size = fs.statSync(destination).size;
          LauncherLogger.info(
            `[Client Mods] Replaced custom mod: ${filename} (${(existing.size / 1024).toFixed(1)} KB)`,
          );
        } else {
          const size = fs.statSync(destination).size;
          mods.push({
            filename,
            enabled: true,
            addedAt: new Date().toISOString(),
            size,
          });
          LauncherLogger.info(
            `[Client Mods] Added custom mod: ${filename} (${(size / 1024).toFixed(1)} KB)`,
          );
        }
      }

      ConfigManager.set({ customClientMods: mods });
    } catch (err) {
      removeFailedImports(created, MOD_IMPORT);
      throw err;
    }
    return mods;
  }

  static setEnabled(filename: string, enabled: boolean): CustomClientMod[] {
    OperationCoordinator.assertCanMutate(
      "Cannot modify client mods while an operation or Minecraft is running.",
    );
    const config = ConfigManager.get();
    const mods = [...(config.customClientMods || [])];
    const mod = mods.find((entry) => entry.filename === filename);
    if (!mod) throw new Error(`Unknown local mod: ${filename}`);
    if (mod.enabled === enabled) return mods;

    const source = modPath(config.gameDir, filename, mod.enabled);
    const destination = modPath(config.gameDir, filename, enabled);
    checkPhysicalAncestrySync(config.gameDir, source, {
      enforceOwnership: true,
      disallowSymlinks: true,
    });
    checkPhysicalAncestrySync(config.gameDir, destination, {
      enforceOwnership: true,
      disallowSymlinks: true,
    });
    if (!fs.existsSync(source))
      throw new ModPolicyError(`${filename} is missing from the mods folder.`);
    if (fs.existsSync(destination))
      throw new ModPolicyError(
        `Cannot toggle ${filename}: destination already exists.`,
      );
    fs.renameSync(source, destination);
    mod.enabled = enabled;
    LauncherLogger.info(
      `[Client Mods] ${enabled ? "Enabled" : "Disabled"} custom mod: ${filename}`,
    );
    ConfigManager.set({ customClientMods: mods });
    return mods;
  }

  static remove(filename: string): CustomClientMod[] {
    OperationCoordinator.assertCanMutate(
      "Cannot modify client mods while an operation or Minecraft is running.",
    );
    const config = ConfigManager.get();
    const mods = [...(config.customClientMods || [])];
    const mod = mods.find((entry) => entry.filename === filename);
    if (!mod) throw new Error(`Unknown local mod: ${filename}`);
    const target = modPath(config.gameDir, filename, mod.enabled);
    checkPhysicalAncestrySync(config.gameDir, target, {
      enforceOwnership: true,
      disallowSymlinks: true,
    });
    fs.rmSync(target, { force: true });
    LauncherLogger.info(`[Client Mods] Removed custom mod: ${filename}`);
    const updated = mods.filter((entry) => entry.filename !== filename);
    ConfigManager.set({ customClientMods: updated });
    return updated;
  }

  static setOfficialEnabled(modId: string, enabled: boolean): string[] {
    OperationCoordinator.assertCanMutate(
      "Cannot modify client mods while an operation or Minecraft is running.",
    );
    const disabled = new Set(ConfigManager.get().disabledClientMods || []);
    if (enabled) disabled.delete(modId);
    else disabled.add(modId);
    LauncherLogger.info(
      `[Client Mods] ${enabled ? "Enabled" : "Disabled"} official mod: ${modId}`,
    );
    const updated = Array.from(disabled).sort();
    ConfigManager.set({ disabledClientMods: updated });
    return updated;
  }
}
