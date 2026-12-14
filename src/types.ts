export interface UserProfile {
  id: string;
  name: string;
  discordId?: string;
  discordTag?: string;
  minecraftUuid?: string;
  minecraftUsername?: string;
  minecraftAccessToken?: string;
  isAdmin: boolean;
  isTech: boolean;
  roles: string[];
  allowedChannels: string[];
}

export interface OnlineMinecraftPlayer {
  uuid: string;
  username: string;
}

export type MinecraftServerState =
  | "starting"
  | "online"
  | "stopping"
  | "offline"
  | "unknown";

export type PresenceFreshness = "live" | "stale" | "unavailable";

export interface ServerStatus {
  server: {
    state: MinecraftServerState;
    managementConnected: boolean;
  };
  players: {
    online: number | null;
    list: OnlineMinecraftPlayer[];
  };
  presence: {
    freshness: PresenceFreshness;
    updatedAt: string | null;
  };
}

export interface LauncherConfig {
  portalUrl: string;
  selectedChannel: "stable" | "beta" | "dev";
  allocatedRamGb: number;
  gameDir: string;
  gameDirConfigured?: boolean;
  /**
   * Top-level entries the game folder already held when it was chosen at
   * first-run setup. Remove game files never deletes these. Main-only.
   */
  gameDirPreexistingEntries?: string[];
  javaPath?: string;
  javaArgs?: string;
  disabledClientMods?: string[];
  customClientMods?: CustomClientMod[];
  customShaderPacks?: CustomShaderPack[];
  customResourcePacks?: CustomResourcePack[];
  noSync?: boolean;
  externalImages?: boolean;
  closeOnGameStart?: boolean;
  trayOnGameStart?: boolean;
  minimizeToTray?: boolean;
  skipAutoJoin?: boolean;
  token?: string;
  refreshToken?: string;
  minecraftAccessToken?: string;
  sessionPortalUrl?: string;
}

export interface DirectoryStatus {
  gameDir: string;
  isConfigured: boolean;
  defaultGameDir: string;
  /** The default is the Store package's own storage, which uninstall deletes. */
  defaultIsAppStorage: boolean;
  exists: boolean;
  hasInstallation: boolean;
}

export interface DirectoryValidationResult {
  valid: boolean;
  reason?: string;
}

export interface DirectoryMoveProgress {
  phase: "preparing" | "moving" | "verifying" | "cleaning" | "complete";
  filesCompleted: number;
  totalFiles: number;
  bytesCompleted: number;
  totalBytes: number;
  currentFile?: string;
  percent: number;
}

export interface DirectoryMoveResult {
  success: boolean;
  gameDir: string;
  previousGameDir: string;
  error?: string;
}

/** Outcome of Settings > Remove game files. */
export interface GameFilesRemovalResultDto {
  /** True when the user dismissed the confirmation; nothing was removed. */
  cancelled: boolean;
  gameDir: string;
  freedBytes: number;
  removedEntries: number;
  /** Top-level entries that couldn't be removed, e.g. locked files. */
  failedEntries: string[];
  /** Entries left in a user-chosen folder because the launcher didn't create them. */
  leftoverEntries: number;
  folderRemoved: boolean;
  settingsReset: boolean;
  /** Reset was requested but skipped because some files couldn't be removed. */
  settingsResetSkipped?: boolean;
  /** Set when signing out couldn't delete the saved sign-in. */
  signOutWarning?: string;
  /** No Sync was on and has been turned off, since there's no game left to launch. */
  noSyncTurnedOff?: boolean;
}

export interface CustomClientMod {
  filename: string;
  enabled: boolean;
  addedAt: string;
  size: number;
}

export interface LauncherUpdateInfo {
  /** Newer launcher version, e.g. "1.5.3". */
  version: string;
  /** GitHub release page for this version (omitted for Store installs). */
  releaseUrl?: string;
  /** Installer for this platform, or the release page when none matches (omitted for Store installs). */
  downloadUrl?: string;
  /** Where the update comes from so the UI knows whether to open GitHub or the Store. */
  source: "github" | "store";
}

export interface CustomShaderPack {
  filename: string;
  addedAt: string;
  size: number;
}

/** A resource pack (.zip) the player added in resourcepacks/. */
export interface CustomResourcePack {
  filename: string;
  addedAt: string;
  size: number;
}

/** One row of the Resource packs tab. */
export interface ResourcePackEntry {
  filename: string;
  /** "pack" for the server's required packs, "custom" for the player's own. */
  source: "pack" | "custom";
  /** The pack's id in the release, for pack packs. */
  id?: string;
  /** True when options.txt lists the pack as selected. */
  enabled: boolean;
  /** False when the file is not in resourcepacks/ yet. */
  installed: boolean;
  size?: number;
  /**
   * Player packs only: how the pack's declared formats compare with the
   * installed Minecraft version ("old" and "new" were made for another one).
   */
  compatibility?: "compatible" | "old" | "new" | "unknown";
}

export interface ResourcePackListing {
  packs: ResourcePackEntry[];
  /** False when options.txt could not be read; enabled is then unknown. */
  optionsReadable: boolean;
  /** False until the first Play places the game options (options.txt). */
  gameOptionsExist: boolean;
  /** Why a pack that was just added could not be turned on. */
  message?: string;
}

export interface SyncProgress {
  status:
    | "idle"
    | "checking"
    | "downloading"
    | "verifying"
    | "staging"
    | "repairing"
    | "complete"
    | "error";
  message: string;
  currentFile?: string;
  filesCompleted: number;
  totalFiles: number;
  percent: number;
  bytesDownloaded: number;
  totalBytes: number;
}

export interface GameLogEntry {
  timestamp: string;
  level: "INFO" | "WARN" | "ERROR" | "CHAT";
  message: string;
}

export interface RequiredResourcePack {
  id: string;
  filename: string;
  path: string;
  sha256: string;
  sha1?: string;
}

export interface ReleaseLaunchConfig {
  autoConnect?: boolean;
  server?: string;
  requiredResourcePacks?: RequiredResourcePack[];
}

export interface MinecraftRuntimeDefinition {
  minecraft: string;
  loader: {
    type: "fabric";
    version: string;
  };
}

export interface ReleaseDescriptor extends MinecraftRuntimeDefinition {
  schemaVersion: number;
  pack: string;
  version: string;
  minimumLauncherVersion: string;
  protocol: number;
  gitCommit?: string | null;
  created: string;
  clientManifest: string;
  serverManifest: string;
  totalMods?: number;
  totalFiles?: number;
  launch?: ReleaseLaunchConfig;
  syncGeneration?: string;
}

export type ConfigPatchMode = "enforce" | "once";

export type MissingFilePolicy = "defer" | "create";

export type ConfigOperation =
  | {
      op: "set";
      path: Array<string | number>;
      value: any;
    }
  | {
      op: "remove";
      path: Array<string | number>;
    }
  | {
      op: "replaceLiteral";
      search: string;
      replacement: string;
      expectedMatches: number;
    };

export interface ConfigPatch {
  id: string;
  revision: number;
  path: string;
  adapter: string;
  mode: ConfigPatchMode;
  missingFile: MissingFilePolicy;
  /** Mod that owns the patch. A patch whose mod is disabled is deferred. */
  modId?: string;
  operations: ConfigOperation[];
}

export interface AppliedConfigPatchState {
  revision: number;
  appliedAt: string;
}

export interface InstallationState {
  pack: string;
  version: string;
  installedAt: string;
  syncGeneration?: string;
  releaseVersion?: string;
  managedResourcePacks?: string[];
  appliedConfigPatches?: Record<string, AppliedConfigPatchState>;
  files: Record<
    string,
    {
      sha256: string;
      size: number;
      policy: string;
      mtimeMs?: number;
      verifiedAt?: string;
    }
  >;
  [key: string]: unknown;
}

export interface RendererUserProfile {
  id: string;
  name: string;
  discordId?: string;
  discordTag?: string;
  minecraftUuid?: string;
  minecraftUsername?: string;
  isAdmin: boolean;
  isTech: boolean;
  roles: string[];
  allowedChannels: string[];
}

export interface RendererSettingsDto {
  portalUrl: string;
  selectedChannel: "stable" | "beta" | "dev";
  allocatedRamGb: number;
  gameDir: string;
  gameDirConfigured?: boolean;
  javaPath?: string;
  javaArgs?: string;
  disabledClientMods?: string[];
  customClientMods?: CustomClientMod[];
  noSync?: boolean;
  externalImages: boolean;
  closeOnGameStart: boolean;
  trayOnGameStart: boolean;
  minimizeToTray: boolean;
  skipAutoJoin: boolean;
}

export interface ModCatalogEntry {
  id: string;
  name?: string;
  filename?: string;
  description?: string;
  side: "client" | "server" | "both";
  categories?: string[];
  source: "official" | "custom";
  /** Absent for mods; "shaderpack" for local shader pack archives. */
  kind?: "mod" | "shaderpack";
  enabled: boolean;
  canDisable: boolean;
  size?: number;
  iconUrl?: string;
  sourceUrl?: string;
}

export interface InstalledRuntimeInfo {
  /** Version of the installed pack. */
  version?: string;
  minecraft: string;
  loader: {
    type: string;
    version: string;
  };
  launch?: ReleaseLaunchConfig;
}

export interface SyncResult {
  success: boolean;
  version: string;
  packName: string;
  message?: string;
  release?: ReleaseDescriptor;
  runtime?: InstalledRuntimeInfo;
}

export type KnownLocationId =
  | "gameDir"
  | "modsDir"
  | "resourcePacksDir"
  | "logsDir"
  | "launcherLog"
  | "minecraftLog";

export interface UpdateSettingsDto {
  portalUrl?: string;
  selectedChannel?: "stable" | "beta" | "dev";
  allocatedRamGb?: number;
  noSync?: boolean;
  javaPath?: string;
  javaArgs?: string;
  externalImages?: boolean;
  closeOnGameStart?: boolean;
  trayOnGameStart?: boolean;
  minimizeToTray?: boolean;
  skipAutoJoin?: boolean;
}

export interface ClearCredentialsResult {
  success: boolean;
  error?: string;
  deletedTarget: boolean;
  deletedTemp: boolean;
  durablyInvalidated: boolean;
  staleRecordIneligible?: boolean;
}

export interface AuthStorageStatusDto {
  backend:
    | "windows_dpapi"
    | "linux_keyring"
    | "macos_keychain"
    | "session_only";
  sessionOnly: boolean;
  persistenceAvailable: boolean;
  sessionPersisted?: boolean;
  lastPersistenceError?: string | null;
  lastCleanupError?: string | null;
}

export interface CosmeticImageResult {
  dataUrl: string;
  mimeType: "image/png" | "image/jpeg" | "image/webp";
  width: number;
  height: number;
}

export interface LampasApi {
  auth: {
    login: () => Promise<{ user: RendererUserProfile }>;
    logout: () => Promise<ClearCredentialsResult>;
    verify: () => Promise<{ valid: boolean; user?: RendererUserProfile }>;
    refresh: () => Promise<{ valid: boolean; user?: RendererUserProfile }>;
    getStorageStatus: () => Promise<AuthStorageStatusDto>;
  };
  cosmetics: {
    getAvatar: () => Promise<CosmeticImageResult | null>;
    getModIcon: (id: string) => Promise<CosmeticImageResult | null>;
  };
  server: {
    getStatus: () => Promise<ServerStatus>;
  };
  sync: {
    start: () => Promise<SyncResult>;
    repair: () => Promise<SyncResult>;
    getModCatalog: () => Promise<ModCatalogEntry[]>;
    getInstalledRuntime: () => Promise<InstalledRuntimeInfo | null>;
    onProgress: (callback: (progress: SyncProgress) => void) => () => void;
  };
  mods: {
    browseAndAdd: () => Promise<CustomClientMod[]>;
    addDropped: (files: File[]) => Promise<CustomClientMod[]>;
    setOfficialEnabled: (id: string, enabled: boolean) => Promise<string[]>;
    setCustomEnabled: (
      filename: string,
      enabled: boolean,
    ) => Promise<CustomClientMod[]>;
    removeCustom: (filename: string) => Promise<CustomClientMod[]>;
  };
  shaders: {
    browseAndAdd: () => Promise<CustomShaderPack[]>;
    addDropped: (files: File[]) => Promise<CustomShaderPack[]>;
    remove: (filename: string) => Promise<CustomShaderPack[]>;
  };
  resourcePacks: {
    list: () => Promise<ResourcePackListing>;
    browseAndAdd: () => Promise<ResourcePackListing>;
    addDropped: (files: File[]) => Promise<ResourcePackListing>;
    setEnabled: (
      filename: string,
      enabled: boolean,
    ) => Promise<ResourcePackListing>;
    remove: (filename: string) => Promise<ResourcePackListing>;
  };
  game: {
    launch: () => Promise<boolean>;
    checkReady: () => Promise<LaunchReadiness>;
    kill: () => Promise<void>;
    isRunning: () => Promise<boolean>;
    onLog: (callback: (entry: GameLogEntry) => void) => () => void;
    onLogBatch: (
      callback: (batch: {
        batchId: number;
        entries: GameLogEntry[];
        dropped: number;
        bytes?: number;
      }) => void,
    ) => () => void;
    onExit: (callback: (code: number | null) => void) => () => void;
  };
  gameDirectory: {
    getStatus: () => Promise<DirectoryStatus>;
    browse: (
      defaultPath?: string,
    ) => Promise<{ canceled: boolean; filePaths: string[] }>;
    validate: (
      targetPath: string,
      currentPath?: string,
    ) => Promise<DirectoryValidationResult>;
    configure: (targetPath: string) => Promise<RendererSettingsDto>;
    move: (targetPath: string) => Promise<DirectoryMoveResult>;
    removeFiles: () => Promise<GameFilesRemovalResultDto>;
    onMoveProgress: (
      callback: (progress: DirectoryMoveProgress) => void,
    ) => () => void;
  };
  config: {
    get: () => Promise<RendererSettingsDto>;
    set: (newConfig: UpdateSettingsDto) => Promise<RendererSettingsDto>;
  };
  window: {
    minimize: () => Promise<void>;
    maximize: () => Promise<void>;
    isMaximized: () => Promise<boolean>;
    close: () => Promise<void>;
  };
  updates: {
    check: () => Promise<LauncherUpdateInfo | null>;
    openStore: () => Promise<string>;
  };
  utils: {
    getAppVersion: () => Promise<string>;
    openPath: (targetPath: string) => Promise<string | void>;
    openSourcePage: (url: string) => Promise<string>;
    openKnownLocation: (location: KnownLocationId) => Promise<string>;
    getLogPath: () => Promise<string>;
    openLogsDir: () => Promise<string>;
    openLogFile: () => Promise<string>;
    getMinecraftLogPath: () => Promise<string>;
    openMinecraftLog: () => Promise<string>;
  };
}

/** Whether Play can launch the game, checked before it syncs the pack. */
export type LaunchReadiness =
  | { ready: true }
  | {
      ready: false;
      reason: "login" | "session" | "link" | "minecraft" | "expired";
      message: string;
    };
