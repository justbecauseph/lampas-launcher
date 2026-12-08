import * as fs from "node:fs";
import * as path from "node:path";
import * as zlib from "node:zlib";
import { hashFile, writeAtomicFileSync } from "./file-transfer";
import {
  checkPhysicalAncestrySync,
  resolveAndContainPath,
} from "./path-policy";
import type { RequiredResourcePack } from "./types";

/**
 * Validates whether a Minecraft server address string is well-formed.
 * Accepts: "play.lampas.town", "play.lampas.town:25565", "127.0.0.1:25565", "localhost", "[::1]:25565"
 * Rejects: "https://...", "play.lampas.town/path", "", "play.lampas.town:99999", etc.
 */
export function isValidServerAddress(server: string): boolean {
  if (!server || typeof server !== "string") return false;
  const trimmed = server.trim();
  if (!trimmed || trimmed !== server) return false;
  if (
    trimmed.includes("://") ||
    trimmed.includes("/") ||
    trimmed.includes("\\") ||
    /\s/.test(trimmed) ||
    trimmed.includes("?") ||
    trimmed.includes("#") ||
    trimmed.includes("@")
  ) {
    return false;
  }

  let host = trimmed;
  let portStr: string | undefined;

  if (trimmed.startsWith("[")) {
    const closeBracket = trimmed.indexOf("]");
    if (closeBracket === -1) return false;
    host = trimmed.substring(1, closeBracket);
    const rest = trimmed.substring(closeBracket + 1);
    if (rest) {
      if (!rest.startsWith(":")) return false;
      portStr = rest.substring(1);
    }
  } else {
    const colonIndex = trimmed.lastIndexOf(":");
    if (colonIndex !== -1 && trimmed.indexOf(":") === colonIndex) {
      // Exactly one colon -> host:port
      host = trimmed.substring(0, colonIndex);
      portStr = trimmed.substring(colonIndex + 1);
    } else if (colonIndex !== -1) {
      // Multiple colons without brackets -> IPv6 address without port
      host = trimmed;
    }
  }

  if (!host) return false;

  if (portStr !== undefined) {
    if (!/^\d+$/.test(portStr)) return false;
    const portNum = parseInt(portStr, 10);
    if (portNum < 1 || portNum > 65535) return false;
  }

  // IPv4 check
  const isIpv4 = /^(\d{1,3}\.){3}\d{1,3}$/.test(host);
  if (isIpv4) {
    const octets = host.split(".").map(Number);
    if (octets.some((o) => o < 0 || o > 255)) return false;
    return true;
  }

  // Hostname check (RFC 1123 / standard domains / localhost)
  const hostnameRegex =
    /^([a-zA-Z0-9]|[a-zA-Z0-9][a-zA-Z0-9-]*[a-zA-Z0-9])(\.([a-zA-Z0-9]|[a-zA-Z0-9][a-zA-Z0-9-]*[a-zA-Z0-9]))*$/;
  if (hostnameRegex.test(host)) {
    return true;
  }

  // IPv6 check
  const isIpv6 = /^([0-9a-fA-F]{0,4}:){2,7}[0-9a-fA-F]{0,4}$/.test(host);
  if (isIpv6) {
    return true;
  }

  return false;
}

/**
 * Resolves <gameDir>/options.txt and refuses a symbolic link or special file
 * there, so a write can never land outside the game folder.
 */
function safeOptionsPath(gameDir: string): string {
  const optionsPath = resolveAndContainPath(gameDir, "options.txt");
  checkPhysicalAncestrySync(gameDir, optionsPath, { disallowSymlinks: true });

  if (fs.existsSync(optionsPath)) {
    const stat = fs.lstatSync(optionsPath);
    if (
      stat.isSymbolicLink() ||
      stat.isFIFO() ||
      stat.isSocket() ||
      stat.isCharacterDevice() ||
      stat.isBlockDevice()
    ) {
      throw new Error(
        "Safety violation: options.txt is a symbolic link or special file.",
      );
    }
  }
  return optionsPath;
}

/** The options.txt identifier Minecraft uses for a pack in resourcepacks/. */
export function resourcePackIdentifier(filename: string): string {
  return filename.startsWith("file/") ? filename : `file/${filename}`;
}

/**
 * True when an options.txt entry names this pack. Minecraft also accepts the
 * bare file name without `file/` (Options.loadSelectedResourcePacks).
 */
function namesPack(entry: string, filename: string): boolean {
  return entry === resourcePackIdentifier(filename) || entry === filename;
}

/** Parses the value of a pack list line; null when it is malformed. */
function parsePackList(rawVal: string): string[] | null {
  try {
    const parsed = JSON.parse(rawVal);
    if (Array.isArray(parsed)) {
      return parsed.filter((x): x is string => typeof x === "string");
    }
  } catch {
    // malformed
  }
  return null;
}

/** Thrown when options.txt does not exist yet; the pack stays off. */
export class GameOptionsMissingError extends Error {
  constructor() {
    super(
      "Press Play once so Minecraft creates its game options, then turn the pack on.",
    );
    this.name = "GameOptionsMissingError";
  }
}

/**
 * Reads the selected resource packs from options.txt. A missing file or a
 * missing line selects nothing; null means the line could not be parsed.
 */
export function readSelectedResourcePacks(gameDir: string): string[] | null {
  const optionsPath = safeOptionsPath(gameDir);
  if (!fs.existsSync(optionsPath)) return [];
  const line = fs
    .readFileSync(optionsPath, "utf-8")
    .split(/\r?\n/)
    .find((l) => l.startsWith("resourcePacks:"));
  if (line === undefined) return [];
  return parsePackList(line.substring("resourcePacks:".length).trim());
}

/** True when a selected list from readSelectedResourcePacks names the pack. */
export function isResourcePackSelected(
  selected: string[],
  filename: string,
): boolean {
  return selected.some((entry) => namesPack(entry, filename));
}

export interface ResourcePackSelectionOptions {
  /** Server pack filenames; a pack turned on goes below them. */
  keepOnTop?: string[];
  /**
   * The pack declares other formats than the game's. Minecraft keeps such a
   * pack selected only while it is also in incompatibleResourcePacks, and
   * drops a compatible pack that is listed there.
   */
  incompatible?: boolean;
}

const UNREADABLE_OPTIONS =
  "The resource pack list in your game options can't be read. Turn the pack on in Minecraft under Options → Resource Packs instead.";

/**
 * Turns one pack in resourcepacks/ on or off in options.txt, on both the
 * `resourcePacks` and `incompatibleResourcePacks` lines. A pack turned on goes
 * below the server's packs, so theirs keep priority as sync orders them; a
 * pack that is already on keeps its place. Other entries and lines keep their
 * order. options.txt is never created here: the pack's starting copy and the
 * keybind patches need sync to place it first.
 */
export function setResourcePackSelected(
  gameDir: string,
  filename: string,
  selected: boolean,
  options: ResourcePackSelectionOptions = {},
): void {
  const optionsPath = safeOptionsPath(gameDir);
  if (!fs.existsSync(optionsPath)) {
    if (!selected) return;
    throw new GameOptionsMissingError();
  }

  const content = fs.readFileSync(optionsPath, "utf-8");
  const eol = content.includes("\r\n") ? "\r\n" : "\n";
  const lines = content.split(/\r?\n/);
  // A file that ends in a newline splits into a last empty string; new lines
  // go before it so the file still ends in one.
  const insertAt =
    lines.length > 0 && lines[lines.length - 1] === ""
      ? lines.length - 1
      : lines.length;

  const readLine = (key: string): { index: number; list: string[] } => {
    const index = lines.findIndex((l) => l.startsWith(`${key}:`));
    if (index === -1) return { index, list: [] };
    const list = parsePackList(lines[index].substring(key.length + 1).trim());
    if (!list) throw new Error(UNREADABLE_OPTIONS);
    return { index, list };
  };

  const packs = readLine("resourcePacks");
  const incompatible = readLine("incompatibleResourcePacks");

  let nextPacks: string[];
  let entry = resourcePackIdentifier(filename);
  if (selected) {
    const existing = packs.list.find((item) => namesPack(item, filename));
    if (existing !== undefined) {
      entry = existing;
      nextPacks = packs.list;
    } else {
      nextPacks = [...packs.list];
      const top = new Set(
        (options.keepOnTop ?? []).map((name) => resourcePackIdentifier(name)),
      );
      const firstTop = nextPacks.findIndex(
        (item) => top.has(item) || top.has(resourcePackIdentifier(item)),
      );
      if (packs.index === -1 && !nextPacks.includes("vanilla")) {
        nextPacks.push("vanilla");
      }
      if (firstTop === -1) nextPacks.push(entry);
      else nextPacks.splice(firstTop, 0, entry);
    }
  } else {
    nextPacks = packs.list.filter((item) => !namesPack(item, filename));
  }

  const nextIncompatible = incompatible.list.filter(
    (item) => !namesPack(item, filename),
  );
  if (selected && options.incompatible) nextIncompatible.push(entry);

  let changed = false;
  const writeLine = (
    key: string,
    current: { index: number; list: string[] },
    next: string[],
  ) => {
    if (JSON.stringify(next) === JSON.stringify(current.list)) return;
    if (current.index === -1 && next.length === 0) return;
    const line = `${key}:${JSON.stringify(next)}`;
    if (current.index === -1) lines.splice(insertAt, 0, line);
    else lines[current.index] = line;
    changed = true;
  };
  // incompatibleResourcePacks first: an appended line shifts no index above.
  writeLine("incompatibleResourcePacks", incompatible, nextIncompatible);
  writeLine("resourcePacks", packs, nextPacks);

  if (!changed) return;
  writeAtomicFileSync(optionsPath, lines.join(eol));
}

/** Largest ZIP central directory read when checking a resource pack. */
const MAX_CENTRAL_DIRECTORY_BYTES = 32 * 1024 * 1024;
/** Largest pack.mcmeta read; real ones are a few hundred bytes. */
const MAX_PACK_MCMETA_BYTES = 1024 * 1024;

interface ZipEntry {
  name: string;
  method: number;
  compressedSize: number;
  localHeaderOffset: number;
}

function invalidZip(archivePath: string): Error {
  return new Error(
    `${path.basename(archivePath)} is not a valid .zip archive.`,
  );
}

/** Reads exactly `length` bytes at `position`, or throws invalidZip. */
function readExact(
  fd: number,
  archivePath: string,
  size: number,
  position: number,
  length: number,
): Buffer {
  if (
    !Number.isSafeInteger(position) ||
    position < 0 ||
    position + length > size
  ) {
    throw invalidZip(archivePath);
  }
  const buffer = Buffer.alloc(length);
  if (fs.readSync(fd, buffer, 0, length, position) !== length) {
    throw invalidZip(archivePath);
  }
  return buffer;
}

/**
 * Reads a ZIP archive's central directory. Offsets in the result are file
 * positions: data prepended to the archive (as Java's ZipFile allows) is
 * accounted for. Throws when the archive has no readable directory.
 */
function readZipDirectory(
  fd: number,
  archivePath: string,
): { entries: ZipEntry[]; size: number } {
  const size = fs.fstatSync(fd).size;
  const read = (position: number, length: number) =>
    readExact(fd, archivePath, size, position, length);

  // End of central directory: 22 bytes plus a comment of up to 65535. A
  // signature inside the comment is skipped by checking the comment length.
  const tailLength = Math.min(size, 22 + 0xffff);
  if (tailLength < 22) throw invalidZip(archivePath);
  const tailStart = size - tailLength;
  const tail = read(tailStart, tailLength);
  let eocd = -1;
  for (let i = tailLength - 22; i >= 0; i--) {
    if (
      tail.readUInt32LE(i) === 0x06054b50 &&
      i + 22 + tail.readUInt16LE(i + 20) === tailLength
    ) {
      eocd = i;
      break;
    }
  }
  if (eocd === -1) throw invalidZip(archivePath);
  const eocdPos = tailStart + eocd;

  let count = tail.readUInt16LE(eocd + 10);
  let cdSize = tail.readUInt32LE(eocd + 12);
  let cdOffset = tail.readUInt32LE(eocd + 16);
  let shift = 0;
  if (count === 0xffff || cdSize === 0xffffffff || cdOffset === 0xffffffff) {
    // ZIP64: the locator sits just before the end record.
    const locator = read(eocdPos - 20, 20);
    if (locator.readUInt32LE(0) !== 0x07064b50) throw invalidZip(archivePath);
    const record = read(Number(locator.readBigUInt64LE(8)), 56);
    if (record.readUInt32LE(0) !== 0x06064b50) throw invalidZip(archivePath);
    count = Number(record.readBigUInt64LE(32));
    cdSize = Number(record.readBigUInt64LE(40));
    cdOffset = Number(record.readBigUInt64LE(48));
  } else {
    // The directory ends where the end record starts; any difference is data
    // prepended to the archive.
    shift = eocdPos - (cdOffset + cdSize);
    if (shift < 0) throw invalidZip(archivePath);
  }
  if (cdSize > MAX_CENTRAL_DIRECTORY_BYTES) {
    throw new Error(
      `${path.basename(archivePath)} holds too many files to check.`,
    );
  }

  const directory = read(cdOffset + shift, cdSize);
  const entries: ZipEntry[] = [];
  let offset = 0;
  for (let i = 0; i < count; i++) {
    if (
      offset + 46 > directory.length ||
      directory.readUInt32LE(offset) !== 0x02014b50
    ) {
      throw invalidZip(archivePath);
    }
    const nameLength = directory.readUInt16LE(offset + 28);
    const extraLength = directory.readUInt16LE(offset + 30);
    const commentLength = directory.readUInt16LE(offset + 32);
    const nameEnd = offset + 46 + nameLength;
    if (nameEnd > directory.length) throw invalidZip(archivePath);
    entries.push({
      name: directory.toString("utf8", offset + 46, nameEnd),
      method: directory.readUInt16LE(offset + 10),
      compressedSize: directory.readUInt32LE(offset + 20),
      localHeaderOffset: directory.readUInt32LE(offset + 42) + shift,
    });
    offset = nameEnd + extraLength + commentLength;
  }
  return { entries, size };
}

/**
 * Lists the entry names of a ZIP archive from its central directory, without
 * reading the entries. Throws when the archive has no readable directory.
 */
export function listZipEntryNames(archivePath: string): string[] {
  const fd = fs.openSync(archivePath, "r");
  try {
    return readZipDirectory(fd, archivePath).entries.map((e) => e.name);
  } finally {
    fs.closeSync(fd);
  }
}

/**
 * Reads one small stored or deflated entry. Returns null when the entry is
 * missing, uses another method or a ZIP64 size, or is too large.
 */
export function readZipEntry(
  archivePath: string,
  name: string,
  maxBytes = MAX_PACK_MCMETA_BYTES,
): Buffer | null {
  const fd = fs.openSync(archivePath, "r");
  try {
    const { entries, size } = readZipDirectory(fd, archivePath);
    const entry = entries.find((e) => e.name === name);
    if (
      !entry ||
      entry.compressedSize === 0xffffffff ||
      entry.localHeaderOffset === 0xffffffff ||
      entry.compressedSize > maxBytes
    ) {
      return null;
    }
    const header = readExact(
      fd,
      archivePath,
      size,
      entry.localHeaderOffset,
      30,
    );
    if (header.readUInt32LE(0) !== 0x04034b50) return null;
    const dataStart =
      entry.localHeaderOffset +
      30 +
      header.readUInt16LE(26) +
      header.readUInt16LE(28);
    const data = readExact(
      fd,
      archivePath,
      size,
      dataStart,
      entry.compressedSize,
    );
    if (entry.method === 0) return data;
    if (entry.method === 8) {
      try {
        return zlib.inflateRawSync(data, { maxOutputLength: maxBytes });
      } catch {
        return null;
      }
    }
    return null;
  } finally {
    fs.closeSync(fd);
  }
}

/**
 * Checks that a .zip is a resource pack Minecraft will list: a lowercase
 * `.zip` name (PackDetector) and pack.mcmeta at the top of the archive.
 * Explains the common mistakes: a pack zipped inside a folder, a shader pack.
 */
export function assertResourcePackArchive(archivePath: string): void {
  const filename = path.basename(archivePath);
  if (!filename.endsWith(".zip")) {
    throw new Error(
      `Minecraft only lists resource packs whose name ends in lowercase .zip. Rename ${filename} and try again.`,
    );
  }
  if (filename.includes("..")) {
    throw new Error(`Rename ${filename} without ".." and try again.`);
  }
  const names = listZipEntryNames(archivePath).map((n) =>
    n.replace(/\\/g, "/"),
  );
  if (names.includes("pack.mcmeta")) return;

  const nested = names.find((n) => n.endsWith("/pack.mcmeta"));
  if (nested) {
    throw new Error(
      `${filename} has its pack.mcmeta inside a folder (${nested.slice(0, -"pack.mcmeta".length)}). Minecraft only lists packs with pack.mcmeta at the top of the zip.`,
    );
  }
  if (names.some((n) => n.startsWith("shaders/"))) {
    throw new Error(
      `${filename} is a shader pack. Add it in Mods under Shaders.`,
    );
  }
  throw new Error(
    `${filename} has no pack.mcmeta, so it isn't a resource pack.`,
  );
}

/** A resource pack format: major and minor (26.2 is 88.0). */
export type PackFormat = [major: number, minor: number];

/**
 * Resource pack format of each Minecraft version the launcher knows, from
 * SharedConstants.RESOURCE_PACK_FORMAT_MAJOR/MINOR.
 */
const GAME_RESOURCE_PACK_FORMATS: Record<string, PackFormat> = {
  "26.2": [88, 0],
};

export function gameResourcePackFormat(
  minecraftVersion: string | undefined,
): PackFormat | null {
  return minecraftVersion
    ? (GAME_RESOURCE_PACK_FORMATS[minecraftVersion] ?? null)
    : null;
}

const MAX_MINOR = 2147483647;
/** PackFormat.lastPreMinorVersion(CLIENT_RESOURCES). */
const LAST_PRE_MINOR_VERSION = 64;

function compareFormat(a: PackFormat, b: PackFormat): number {
  return a[0] !== b[0] ? a[0] - b[0] : a[1] - b[1];
}

function readFormat(value: unknown, defaultMinor: number): PackFormat | null {
  const isInt = (v: unknown): v is number =>
    typeof v === "number" && Number.isInteger(v) && v >= 0;
  if (isInt(value)) return [value, defaultMinor];
  if (Array.isArray(value) && value.length >= 1 && value.every(isInt)) {
    return value.length > 1 ? [value[0], value[1]] : [value[0], defaultMinor];
  }
  return null;
}

/**
 * The format range a pack.mcmeta declares, following PackFormat's codec:
 * min_format/max_format, else supported_formats, else pack_format. Null when
 * it declares none or the file is not JSON.
 */
export function declaredPackFormats(
  mcmeta: string,
): { min: PackFormat; max: PackFormat } | null {
  let pack: any;
  try {
    pack = JSON.parse(mcmeta.replace(/^﻿/, ""))?.pack;
  } catch {
    return null;
  }
  if (!pack || typeof pack !== "object") return null;

  if (pack.min_format !== undefined || pack.max_format !== undefined) {
    const min = readFormat(pack.min_format, 0);
    const max = readFormat(pack.max_format, MAX_MINOR);
    return min && max && compareFormat(min, max) <= 0 ? { min, max } : null;
  }
  const supported = pack.supported_formats;
  if (supported !== undefined) {
    let range: [number, number] | null = null;
    if (Number.isInteger(supported)) range = [supported, supported];
    else if (
      Array.isArray(supported) &&
      supported.length === 2 &&
      supported.every(Number.isInteger)
    ) {
      range = [supported[0], supported[1]];
    } else if (
      supported &&
      Number.isInteger(supported.min_inclusive) &&
      Number.isInteger(supported.max_inclusive)
    ) {
      range = [supported.min_inclusive, supported.max_inclusive];
    }
    // Without min_format, formats past the last pre-minor version are refused.
    return range && range[0] <= range[1] && range[1] <= LAST_PRE_MINOR_VERSION
      ? { min: [range[0], 0], max: [range[1], 0] }
      : null;
  }
  if (
    Number.isInteger(pack.pack_format) &&
    pack.pack_format <= LAST_PRE_MINOR_VERSION
  ) {
    return { min: [pack.pack_format, 0], max: [pack.pack_format, 0] };
  }
  return null;
}

export type PackCompatibility = "compatible" | "old" | "new" | "unknown";

/** PackCompatibility.forVersion, for a pack file and the game's format. */
export function resourcePackCompatibility(
  archivePath: string,
  game: PackFormat | null,
): PackCompatibility {
  if (!game) return "unknown";
  let mcmeta: Buffer | null = null;
  try {
    mcmeta = readZipEntry(archivePath, "pack.mcmeta");
  } catch {
    return "unknown";
  }
  const range = mcmeta ? declaredPackFormats(mcmeta.toString("utf-8")) : null;
  if (!range) return "unknown";
  if (compareFormat(range.max, game) < 0) return "old";
  if (compareFormat(game, range.min) < 0) return "new";
  return "compatible";
}

/**
 * Reconciles the resource pack list for options.txt:
 * - Removes old Lampas-managed packs that are no longer in the current required list.
 * - Preserves all existing user-selected resource packs and their relative order.
 * - Ensures all current required packs are included in deterministic manifest order.
 */
export function reconcileResourcePacks(
  existingPacks: string[],
  currentRequired: string[],
  oldManaged: string[],
): string[] {
  const currentSet = new Set(currentRequired);
  const oldSet = new Set(oldManaged);
  const dedupedRequired = Array.from(new Set(currentRequired));

  // 1. Preserve existing user-selected packs that were never managed and aren't in the new required list
  const userPacks = existingPacks.filter(
    (item) => !oldSet.has(item) && !currentSet.has(item),
  );

  // 2. Build reconciled list: user packs + deterministic required packs
  const reconciled = [...userPacks];
  for (const req of dedupedRequired) {
    if (!reconciled.includes(req)) {
      reconciled.push(req);
    }
  }

  // If user had no packs at all and existing had vanilla, ensure vanilla is kept at top if present
  if (existingPacks.includes("vanilla") && !reconciled.includes("vanilla")) {
    reconciled.unshift("vanilla");
  }

  return reconciled;
}

/**
 * Verifies that all required Lampas resource packs exist on disk, match size, and pass SHA-256 hash checks.
 */
export async function verifyRequiredResourcePacks(
  gameDir: string,
  requiredPacks: RequiredResourcePack[],
): Promise<void> {
  if (!requiredPacks || requiredPacks.length === 0) return;

  for (const pack of requiredPacks) {
    const candidatePaths = [
      path.join(gameDir, pack.path || ""),
      path.join(gameDir, "resourcepacks", pack.filename),
    ];
    const resolvedPath = candidatePaths.find((p) => fs.existsSync(p));
    if (!resolvedPath) {
      throw new Error(
        `Unable to prepare required Lampas resource pack (${pack.id}): File missing at ${pack.path || pack.filename}. Run Repair and try again.`,
      );
    }

    if (pack.sha256) {
      const actualHash = await hashFile(resolvedPath, "sha256");
      if (actualHash.toLowerCase() !== pack.sha256.toLowerCase()) {
        throw new Error(
          `Required resource pack '${pack.id}' failed integrity verification.\nExpected: ${pack.sha256}\nActual:   ${actualHash}\nRun Repair.`,
        );
      }
    }
  }
}

export interface ReconcileRequiredOptions {
  required: RequiredResourcePack[];
  previousManaged: string[];
}

/**
 * Reconciles required resource packs in options.txt with explicit previous ownership state.
 * Does NOT mutate installation.json directly.
 */
export async function reconcileRequiredResourcePacks(
  gameDir: string,
  options: ReconcileRequiredOptions,
): Promise<string[]> {
  // oxlint-disable-next-line typescript/no-useless-default-assignment -- exported API; the defaults keep an omitted field from throwing, and current callers already pass arrays
  const { required = [], previousManaged = [] } = options;

  // 1. Real SHA-256 verification on required packs
  if (required.length > 0) {
    await verifyRequiredResourcePacks(gameDir, required);
  }

  const oldManagedIdentifiers = previousManaged.map((f) =>
    f.startsWith("file/") ? f : `file/${f}`,
  );
  const currentRequiredIdentifiers = required.map((p) =>
    p.filename.startsWith("file/") ? p.filename : `file/${p.filename}`,
  );
  const currentFilenames = required.map((p) => p.filename);

  // If there are no required packs AND no previous managed packs, nothing to change in options.txt
  if (required.length === 0 && previousManaged.length === 0) {
    return [];
  }

  // 2. Locate and safely update <gameDir>/options.txt
  const optionsPath = safeOptionsPath(gameDir);

  const writeSafeBackup = (backupContent: string) => {
    const backupPath = resolveAndContainPath(
      gameDir,
      "options.txt.lampas-backup",
    );
    checkPhysicalAncestrySync(gameDir, backupPath, { disallowSymlinks: true });
    if (fs.existsSync(backupPath)) {
      const bStat = fs.lstatSync(backupPath);
      if (
        bStat.isSymbolicLink() ||
        bStat.isFIFO() ||
        bStat.isSocket() ||
        bStat.isCharacterDevice() ||
        bStat.isBlockDevice()
      ) {
        fs.unlinkSync(backupPath);
      }
    }
    writeAtomicFileSync(backupPath, backupContent);
  };

  if (!fs.existsSync(optionsPath)) {
    if (required.length > 0) {
      const defaultPacks = ["vanilla", ...currentRequiredIdentifiers];
      const uniquePacks = Array.from(new Set(defaultPacks));
      const content = `resourcePacks:${JSON.stringify(uniquePacks)}\n`;
      writeAtomicFileSync(optionsPath, content);
    }
  } else {
    const content = fs.readFileSync(optionsPath, "utf-8");
    const eol = content.includes("\r\n") ? "\r\n" : "\n";
    const lines = content.split(/\r?\n/);
    const lineIndex = lines.findIndex((l) => l.startsWith("resourcePacks:"));

    if (lineIndex === -1) {
      if (required.length > 0) {
        const defaultPacks = ["vanilla", ...currentRequiredIdentifiers];
        const uniquePacks = Array.from(new Set(defaultPacks));
        const newLine = `resourcePacks:${JSON.stringify(uniquePacks)}`;
        const newContent =
          content.endsWith("\n") || content.endsWith("\r")
            ? `${content}${newLine}${eol}`
            : `${content}${eol}${newLine}${eol}`;
        writeAtomicFileSync(optionsPath, newContent);
      }
    } else {
      const rawLine = lines[lineIndex];
      const rawVal = rawLine.substring("resourcePacks:".length).trim();
      let parsedList: string[] | null = null;

      try {
        const parsed = JSON.parse(rawVal);
        if (Array.isArray(parsed)) {
          parsedList = parsed.filter((x) => typeof x === "string");
        }
      } catch {
        // parsing failed
      }

      if (!parsedList) {
        // Malformed resourcePacks line: backup options.txt and safely reconstruct only this setting
        writeSafeBackup(content);

        const reconstructed = ["vanilla", ...currentRequiredIdentifiers];
        lines[lineIndex] =
          `resourcePacks:${JSON.stringify(Array.from(new Set(reconstructed)))}`;
        writeAtomicFileSync(optionsPath, lines.join(eol));
      } else {
        const reconciled = reconcileResourcePacks(
          parsedList,
          currentRequiredIdentifiers,
          oldManagedIdentifiers,
        );
        const newRawVal = JSON.stringify(reconciled);

        if (newRawVal !== rawVal) {
          lines[lineIndex] = `resourcePacks:${newRawVal}`;
          writeAtomicFileSync(optionsPath, lines.join(eol));
        }
      }
    }
  }

  return currentFilenames;
}

/**
 * Backward-compatible helper for verifying and reconciling required packs in options.txt.
 * NOTE: Sync is the sole owner of installation state; this helper does NOT write installation.json.
 */
export async function ensureRequiredResourcePacks(
  gameDir: string,
  requiredPacks: RequiredResourcePack[],
): Promise<string[]> {
  const stateFile = path.join(gameDir, ".lampas", "installation.json");
  let previousManaged: string[] = [];

  if (fs.existsSync(stateFile)) {
    try {
      const prevState = JSON.parse(fs.readFileSync(stateFile, "utf-8"));
      previousManaged = prevState.managedResourcePacks || [];
    } catch {}
  }

  return reconcileRequiredResourcePacks(gameDir, {
    required: requiredPacks,
    previousManaged,
  });
}
