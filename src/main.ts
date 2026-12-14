import {
  app,
  BrowserWindow,
  dialog,
  Menu,
  nativeImage,
  shell,
  Tray,
} from "electron";
import * as fs from "node:fs";
import * as path from "node:path";
import {
  ConfigManager,
  validateWebUrl,
  PortalPolicy,
  getUserDataDir,
  getDefaultGameDir,
  getLauncherDefaultGameDirs,
  getStorePackageCacheDir,
  toExternalPath,
} from "./config";
import {
  GameFilesRemovalError,
  planGameFilesRemoval,
  removeGameFiles,
} from "./game-files-removal";
import { SessionManager } from "./session-manager";
import { LauncherAuth } from "./auth";
import { LauncherSync, modCatalogAccessError } from "./sync";
import {
  GameRunner,
  LAUNCH_SIGN_IN_MESSAGES,
  parseJavaArgs,
  resolveLaunchIdentity,
} from "./game-runner";
import {
  ClientModManager,
  ResourcePackManager,
  ShaderPackManager,
} from "./client-mods";
import { LauncherUpdateChecker, STORE_APP_URI } from "./update-check";
import { LauncherLogger } from "./logger";
import { GameDirectoryManager } from "./game-directory";
import { ServerStatusClient } from "./server-status";
import {
  OperationCoordinator,
  safeSend as safeSendToWindow,
} from "./operations";
import { BoundedLogBatchTransport } from "./game-log-stream";
import { createGameStartWatcher } from "./game-start-watcher";
import { CosmeticImageBroker, createModIconResolver } from "./cosmetic-images";
import {
  classifyJavaArgs,
  IpcBoundary,
  IpcSchemas,
  IpcSecurityError,
  IpcValidationError,
  AuthRequiredError,
  UserCancelledError,
  ModPolicyError,
  registerSecureHandler,
  registerSecureListener,
  validateModPaths,
  validateShaderPackPaths,
  validateResourcePackPaths,
} from "./ipc-boundary";
import type {
  DirectoryMoveProgress,
  SyncProgress,
  UserProfile,
  LauncherConfig,
  RendererUserProfile,
  RendererSettingsDto,
  LaunchReadiness,
  UpdateSettingsDto,
  GameFilesRemovalResultDto,
} from "./types";

let mainWindow: BrowserWindow | null = null;
/** Present only while the launcher waits in the tray with its window destroyed. */
let launcherTray: Tray | null = null;
/**
 * Exit code of a game that ended while the launcher was in the tray. The
 * window rebuilt for it has no listener yet when the game exits, so the code
 * is sent once that window has loaded.
 */
let pendingTrayGameExit: { code: number | null } | null = null;
const launcherUpdateChecker = new LauncherUpdateChecker(() => app.getVersion());
let logTransport: BoundedLogBatchTransport | null = null;
let adoptionAnnounced = false;

function safeSend(channel: string, ...args: any[]): void {
  safeSendToWindow(mainWindow, channel, ...args);
}

/**
 * The launcher window, once its document has loaded. A window rebuilt from the
 * tray while Minecraft runs is still loading when game output arrives; a log
 * batch sent then reaches no listener, is never acknowledged, and would stop
 * the log transport for the life of that window.
 */
function loadedMainWindow(): BrowserWindow | null {
  if (!mainWindow || mainWindow.isDestroyed()) return null;
  return mainWindow.webContents.isLoading() ? null : mainWindow;
}

/**
 * Tells the launcher window that Minecraft exited. From the tray, the window
 * is rebuilt first; a window still loading gets the message once it has
 * loaded, so the crash notice is not lost.
 */
function sendGameExit(code: number | null): void {
  if (launcherTray) {
    restoreLauncherFromTray({ code });
    return;
  }
  if (mainWindow && !mainWindow.isDestroyed() && !loadedMainWindow()) {
    mainWindow.webContents.once("did-finish-load", () => {
      safeSend("game:exit", code);
    });
    return;
  }
  safeSend("game:exit", code);
}

function toRendererSettingsDto(config: LauncherConfig): RendererSettingsDto {
  return {
    portalUrl: config.portalUrl,
    selectedChannel: config.selectedChannel,
    allocatedRamGb: config.allocatedRamGb,
    gameDir: config.gameDir,
    gameDirConfigured: config.gameDirConfigured,
    javaPath: config.javaPath,
    javaArgs: config.javaArgs,
    disabledClientMods: config.disabledClientMods,
    customClientMods: config.customClientMods,
    noSync: config.noSync,
    externalImages: Boolean(config.externalImages),
    closeOnGameStart: Boolean(config.closeOnGameStart),
    trayOnGameStart: Boolean(config.trayOnGameStart),
    minimizeToTray: Boolean(config.minimizeToTray),
    skipAutoJoin: Boolean(config.skipAutoJoin),
  };
}

/** Settings only the launcher reads, never the running game. */
const LAUNCHER_ONLY_SETTING_KEYS: ReadonlySet<string> = new Set([
  "closeOnGameStart",
  "trayOnGameStart",
  "minimizeToTray",
]);

/**
 * Settings changes are refused while Minecraft runs, except a payload made
 * only of LAUNCHER_ONLY_SETTING_KEYS: the launcher reads those alone, so the
 * player can change them while the game runs. Any other key keeps the full
 * guard.
 */
function assertCanUpdateSettings(payload: UpdateSettingsDto): void {
  const keys = Object.keys(payload);
  if (
    keys.length > 0 &&
    keys.every((key) => LAUNCHER_ONLY_SETTING_KEYS.has(key))
  ) {
    OperationCoordinator.assertCanMutateWhileGameRuns("update configuration");
    return;
  }
  OperationCoordinator.assertCanMutate("update configuration");
}

/**
 * Wait between the game start marker and closing the launcher. The marker
 * comes near the end of the first resource reload, before the auto-join to the
 * server, so the wait lets a crash during the join still show in the launcher.
 */
const CLOSE_AFTER_GAME_START_DELAY_MS = 15_000;
let closeAfterGameStartDelayMs = CLOSE_AFTER_GAME_START_DELAY_MS;
let closeAfterGameStartTimer: ReturnType<typeof setTimeout> | null = null;

/**
 * Test-only: replaces the wait before closing, so the boundary harness does not
 * sleep for 15 s. Pass null to restore the default.
 */
export function setCloseAfterGameStartDelayForTesting(ms: number | null): void {
  closeAfterGameStartDelayMs = ms ?? CLOSE_AFTER_GAME_START_DELAY_MS;
}

/**
 * Starts the wait that ends in closing the launcher. The setting and the game
 * state are checked when the wait ends, not here, so a change made during the
 * wait still applies.
 */
function scheduleCloseAfterGameStart(): void {
  cancelCloseAfterGameStart();
  closeAfterGameStartTimer = setTimeout(() => {
    closeAfterGameStartTimer = null;
    closeLauncherAfterGameStart();
  }, closeAfterGameStartDelayMs);
}

function cancelCloseAfterGameStart(): void {
  if (closeAfterGameStartTimer === null) return;
  clearTimeout(closeAfterGameStartTimer);
  closeAfterGameStartTimer = null;
}

/**
 * When the wait ends and Minecraft is still running, quits the launcher if the
 * player turned on closeOnGameStart, or moves it to the tray if they turned on
 * trayOnGameStart. The game is detached, so after a quit it keeps running and
 * the next launcher start adopts it.
 */
function closeLauncherAfterGameStart(): void {
  const config = ConfigManager.get();
  if (!config.closeOnGameStart && !config.trayOnGameStart) return;
  if (!GameRunner.isGameRunning()) return;
  if (OperationCoordinator.isBusy()) {
    LauncherLogger.info(
      "Minecraft has started, but the launcher stays open because another operation is running.",
    );
    return;
  }
  if (config.closeOnGameStart) {
    LauncherLogger.info(
      "Minecraft has started; closing the launcher as set in Settings",
    );
    app.quit();
    return;
  }
  LauncherLogger.info(
    "Minecraft has started; moving the launcher to the tray as set in Settings",
  );
  moveLauncherToTray();
}

function launcherIconPath(): string {
  return path.join(__dirname, "../assets/lampas.png");
}

/**
 * Destroys the launcher window and leaves a tray icon, so the renderer
 * process and its memory are released. The main process keeps running: it
 * still watches the game and brings the window back when the game exits or
 * the player clicks the icon.
 *
 * While an operation such as a sync runs, the window is only hidden: a
 * rebuilt window would not know about the operation or show its progress.
 */
function moveLauncherToTray(): void {
  if (!mainWindow || mainWindow.isDestroyed()) return;
  if (!launcherTray) {
    const gameRunning = GameRunner.isGameRunning();
    const iconPath = launcherIconPath();
    let icon = fs.existsSync(iconPath)
      ? nativeImage.createFromPath(iconPath)
      : nativeImage.createEmpty();
    // lampas.png is full size; the tray shows a small icon.
    if (!icon.isEmpty()) icon = icon.resize({ width: 32, height: 32 });
    launcherTray = new Tray(icon);
    launcherTray.setToolTip(
      gameRunning
        ? "Lampas Launcher (Minecraft is running)"
        : "Lampas Launcher",
    );
    launcherTray.setContextMenu(
      Menu.buildFromTemplate([
        {
          label: "Open Lampas Launcher",
          click: () => restoreLauncherFromTray(),
        },
        { type: "separator" },
        {
          label: gameRunning
            ? "Quit launcher (Minecraft keeps running)"
            : "Quit Lampas Launcher",
          click: () => app.quit(),
        },
      ]),
    );
    launcherTray.on("click", () => restoreLauncherFromTray());
  }
  if (OperationCoordinator.isBusy()) {
    mainWindow.hide();
    return;
  }
  // The tray exists before the window goes, so window-all-closed sees it and
  // does not quit the launcher.
  mainWindow.destroy();
}

function destroyLauncherTray(): void {
  if (!launcherTray) return;
  launcherTray.destroy();
  launcherTray = null;
}

/**
 * Brings the launcher window back from the tray: shows a hidden window, or
 * rebuilds a destroyed one. With gameExit, the window is told that Minecraft
 * exited (a rebuilt one once it has loaded), so a crash still shows.
 */
function restoreLauncherFromTray(gameExit?: { code: number | null }): void {
  if (!launcherTray) return;
  destroyLauncherTray();
  if (mainWindow && !mainWindow.isDestroyed()) {
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
    if (gameExit) safeSend("game:exit", gameExit.code);
    return;
  }
  pendingTrayGameExit = gameExit ?? null;
  createWindow();
}

const cosmeticImageBroker = new CosmeticImageBroker({
  isEnabled: () => Boolean(ConfigManager.get().externalImages),
  getUser: () => SessionManager.getCurrentUser(),
  resolveModIcon: createModIconResolver(() => LauncherSync.getModCatalog()),
});
SessionManager.addSessionListener((credentials) => {
  // The official mod list is fetched with the session token, so a sign-in,
  // sign-out or refreshed token must not reuse a list fetched before it.
  LauncherSync.invalidateModCatalog();
  if (!credentials) cosmeticImageBroker.clear();
});

function toRendererUserProfile(
  user?: UserProfile,
): RendererUserProfile | undefined {
  if (!user) return undefined;
  return {
    id: user.id,
    name: user.name,
    discordId: user.discordId,
    discordTag: user.discordTag,
    minecraftUuid: user.minecraftUuid,
    minecraftUsername: user.minecraftUsername,
    isAdmin: user.isAdmin,
    isTech: user.isTech,
    roles: user.roles,
    allowedChannels: user.allowedChannels,
  };
}

function createWindow() {
  const iconPath = launcherIconPath();
  const appIcon = fs.existsSync(iconPath)
    ? nativeImage.createFromPath(iconPath)
    : undefined;

  mainWindow = new BrowserWindow({
    width: 1180,
    height: 800,
    minWidth: 1100,
    minHeight: 600,
    frame: false,
    titleBarStyle: process.platform === "darwin" ? "hidden" : undefined,
    backgroundColor: "#0b0f0e",
    icon: appIcon,
    show: false,
    webPreferences: {
      preload: path.join(__dirname, "preload.js"),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      webSecurity: true,
      allowRunningInsecureContent: false,
    },
  });

  IpcBoundary.setMainWindow(mainWindow);

  // Navigation, redirect, window open, webview, and permission lockdown
  mainWindow.webContents.setWindowOpenHandler?.(({ url }) => {
    if (url.startsWith("http://") || url.startsWith("https://")) {
      try {
        const validUrl = validateWebUrl(url);
        void shell.openExternal(validUrl);
      } catch (err: any) {
        LauncherLogger.warn(
          `[Window Open] Rejected URL: ${err?.message || err}`,
        );
      }
    }
    return { action: "deny" };
  });

  mainWindow.webContents.on("will-navigate", (event, url) => {
    event.preventDefault();
    LauncherLogger.warn(
      `[Navigation] Blocked attempt to navigate window to: ${url}`,
    );
  });

  mainWindow.webContents.on("will-redirect", (event, url) => {
    event.preventDefault();
    LauncherLogger.warn(
      `[Redirect] Blocked attempt to redirect window to: ${url}`,
    );
  });

  mainWindow.webContents.on("will-attach-webview", (event) => {
    event.preventDefault();
    LauncherLogger.warn("[Security] Denied attempt to attach webview");
  });

  mainWindow.webContents.session?.setPermissionRequestHandler(
    (_webContents, permission, callback) => {
      LauncherLogger.warn(
        `[Permissions] Denied permission request: ${permission}`,
      );
      callback(false);
    },
  );

  mainWindow.webContents.session?.setPermissionCheckHandler?.(
    (_webContents, permission, requestingOrigin) => {
      LauncherLogger.warn(
        `[Permissions] Denied permission check: ${permission} from ${requestingOrigin}`,
      );
      return false;
    },
  );

  mainWindow.webContents.session?.webRequest?.onHeadersReceived?.(
    (details, callback) => {
      const responseHeaders = { ...details.responseHeaders };
      const csp =
        "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self' data:; img-src 'self' data: blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'; object-src 'none';";
      responseHeaders["Content-Security-Policy"] = [csp];
      responseHeaders["X-Content-Type-Options"] = ["nosniff"];
      responseHeaders["X-Frame-Options"] = ["DENY"];
      callback({ responseHeaders });
    },
  );

  mainWindow.webContents.on(
    "console-message",
    (_event, level, message, line, sourceId) => {
      LauncherLogger.info(
        `[Renderer Console] (level ${level}) ${message} (${sourceId}:${line})`,
      );
    },
  );

  mainWindow.webContents.on("render-process-gone", (_event, details) => {
    LauncherLogger.error(
      `[Renderer Crash] Render process gone: ${JSON.stringify(details)}`,
    );
  });

  mainWindow.once("ready-to-show", () => {
    mainWindow?.show();
  });

  if (pendingTrayGameExit) {
    const gameExit = pendingTrayGameExit;
    pendingTrayGameExit = null;
    mainWindow.webContents.once("did-finish-load", () => {
      safeSend("game:exit", gameExit.code);
    });
  }

  // Minimizing from the title bar, the taskbar or a shortcut all end here.
  // The window is left on the next tick, after Electron finishes the minimize.
  mainWindow.on("minimize", () => {
    if (!ConfigManager.get().minimizeToTray) return;
    setImmediate(() => moveLauncherToTray());
  });

  mainWindow.on("closed", () => {
    mainWindow = null;
    IpcBoundary.setMainWindow(null);
    logTransport?.resetReceiver();
  });

  // Packaged vs development renderer loading (installed AFTER all security protections)
  const isPackaged = IpcBoundary.isPackagedProduction();
  const prodPath = path.join(__dirname, "renderer/index.html");

  if (isPackaged) {
    if (!fs.existsSync(prodPath)) {
      LauncherLogger.error(
        `[Fatal Startup] Packaged renderer not found at: ${prodPath}`,
      );
      throw new Error(`Packaged renderer not found at: ${prodPath}`);
    }
    void mainWindow.loadFile(prodPath);
  } else {
    const devServerUrl = process.env.VITE_DEV_SERVER_URL;
    if (devServerUrl) {
      try {
        const parsed = new URL(devServerUrl);
        if (
          (parsed.hostname === "localhost" ||
            parsed.hostname === "127.0.0.1") &&
          (parsed.protocol === "http:" || parsed.protocol === "https:")
        ) {
          void mainWindow.loadURL(devServerUrl);
        } else {
          throw new Error(
            `Refusing to load untrusted VITE_DEV_SERVER_URL: ${devServerUrl}`,
          );
        }
      } catch (err: any) {
        LauncherLogger.error(`[Startup Error] ${err.message}`);
        throw err;
      }
    } else if (fs.existsSync(prodPath)) {
      void mainWindow.loadFile(prodPath);
    } else {
      const devFallback = path.join(__dirname, "../ui/index.html");
      if (!fs.existsSync(devFallback)) {
        throw new Error(`Renderer index.html not found at: ${devFallback}`);
      }
      void mainWindow.loadFile(devFallback);
    }
  }
}

// Only one launcher may run per user-data directory. A second launch hands
// off to the running instance (which brings its window forward) and exits,
// so two launchers never race over the game-session record or the game files.
const hasSingleInstanceLock =
  typeof app.requestSingleInstanceLock === "function"
    ? app.requestSingleInstanceLock()
    : true;
if (!hasSingleInstanceLock) {
  app.quit();
} else {
  app.on("second-instance", () => {
    if (launcherTray) {
      restoreLauncherFromTray();
      return;
    }
    if (!mainWindow || mainWindow.isDestroyed()) return;
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
  });
}

void app.whenReady().then(async () => {
  if (!hasSingleInstanceLock) return;
  LauncherLogger.init();
  LauncherLogger.info(
    `Lampas Launcher initialized (App: ${app.getName()} ${app.getVersion()})`,
  );

  // Establish main-owned startup policy for document trust
  IpcBoundary.initializeStartupPolicy({
    isPackaged: Boolean(app.isPackaged),
    appPath:
      typeof app.getAppPath === "function"
        ? app.getAppPath()
        : path.resolve(__dirname, ".."),
    devEndpoint: !app.isPackaged
      ? process.env.VITE_DEV_SERVER_URL || "http://localhost:5173"
      : null,
  });

  if (!app.isPackaged) {
    PortalPolicy.configureDevelopmentPolicy({
      allowLoopback: true,
      allowedRemoteHosts: process.env.LAMPAS_ALLOWED_PORTAL_HOSTS
        ? process.env.LAMPAS_ALLOWED_PORTAL_HOSTS.split(",")
            .map((h) => h.trim())
            .filter(Boolean)
        : undefined,
    });
  }

  try {
    await GameDirectoryManager.recoverInterruptedMove();
  } catch (err: any) {
    LauncherLogger.error(
      `Failed to process move journal recovery: ${err.message}`,
    );
    OperationCoordinator.blockMutations(err.message);
  }

  // Adoption of a game left running by a previous launcher session proceeds
  // in the background so the window appears at once. While it is pending,
  // GameRunner reports the game as running, and game:isRunning waits for the
  // outcome before answering the renderer.
  const adoptionSettled: Promise<{ pid: number } | null> =
    GameRunner.adoptRunningGame((code) => {
      logTransport?.flushSession();
      LauncherLogger.info(
        "Minecraft process from a previous launcher session exited",
      );
      sendGameExit(code);
    })
      .then((adopted) => {
        if (adopted) {
          LauncherLogger.info(
            `[Game] Adopted running Minecraft process ${adopted.pid} from a previous launcher session`,
          );
        }
        return adopted;
      })
      .catch((err: any) => {
        LauncherLogger.warn(
          `[Game] Could not check for a running Minecraft process: ${err?.message || err}`,
        );
        return null;
      });

  createWindow();

  logTransport = new BoundedLogBatchTransport(loadedMainWindow);
  registerSecureListener("game:logAck", IpcSchemas.logAck, (event, data) => {
    const targetId = mainWindow?.webContents?.id;
    if (targetId === undefined || event.sender.id !== targetId) {
      LauncherLogger.warn(
        `[LogTransport] Ignored ACK from unauthorized sender ${event.sender.id} (expected ${targetId})`,
      );
      return;
    }
    logTransport?.onRendererAck(data.batchId, event.sender.id);
  });

  // IPC Handlers: Window Controls
  registerSecureHandler("window:minimize", IpcSchemas.noArgs, () =>
    mainWindow?.minimize(),
  );
  registerSecureHandler("window:maximize", IpcSchemas.noArgs, () => {
    if (mainWindow?.isMaximized()) {
      mainWindow.unmaximize();
    } else {
      mainWindow?.maximize();
    }
  });
  registerSecureHandler(
    "window:isMaximized",
    IpcSchemas.noArgs,
    () => mainWindow?.isMaximized() ?? false,
  );
  registerSecureHandler("window:close", IpcSchemas.noArgs, () =>
    mainWindow?.close(),
  );

  // Helpers: physical ancestry and path containment
  function isPathWithinOrEqual(childPath: string, parentPath: string): boolean {
    const normChild = path.normalize(path.resolve(childPath));
    const normParent = path.normalize(path.resolve(parentPath));
    const rel = path.relative(normParent, normChild);
    if (rel === "" || rel === ".") return true;
    if (rel.startsWith("..") || path.isAbsolute(rel)) return false;
    if (process.platform === "win32") {
      const parentLower = normParent.toLowerCase().replace(/[\\/]+$/, "");
      const childLower = normChild.toLowerCase();
      return (
        childLower === parentLower ||
        childLower.startsWith(parentLower + path.sep)
      );
    }
    return true;
  }

  function findExistingAncestor(p: string): string {
    let current = path.resolve(p);
    while (!fs.existsSync(current)) {
      const parent = path.dirname(current);
      if (parent === current) break;
      current = parent;
    }
    return current;
  }

  // Helper: validate known location identifiers, expected types, physical ancestry, and canonical roots
  type KnownLocationId =
    | "gameDir"
    | "modsDir"
    | "resourcePacksDir"
    | "logsDir"
    | "launcherLog"
    | "minecraftLog";
  const knownLocationIds: KnownLocationId[] = [
    "gameDir",
    "modsDir",
    "resourcePacksDir",
    "logsDir",
    "launcherLog",
    "minecraftLog",
  ];

  function resolveAndValidateKnownLocation(locationId: string): string {
    if (typeof locationId !== "string" || !locationId.trim()) {
      throw new IpcValidationError(
        "Location identifier must be a non-empty string.",
      );
    }
    const id = locationId.trim() as KnownLocationId;
    const config = ConfigManager.get();

    let targetPath: string;
    let expectedType: "dir" | "file";
    let createIfMissing = false;
    let missingErrorMessage: string | undefined;
    let canonicalAuthorizedRoot: string;

    switch (id) {
      case "gameDir": {
        targetPath = path.resolve(config.gameDir);
        expectedType = "dir";
        createIfMissing = true;
        const nearestAncestor = findExistingAncestor(targetPath);
        if (!fs.existsSync(nearestAncestor)) {
          throw new IpcValidationError(
            `Game directory ancestor does not exist: ${targetPath}`,
          );
        }
        canonicalAuthorizedRoot = fs.realpathSync(nearestAncestor);
        break;
      }
      case "modsDir": {
        const rawGameDir = path.resolve(config.gameDir);
        if (!fs.existsSync(rawGameDir)) {
          fs.mkdirSync(rawGameDir, { recursive: true });
        }
        canonicalAuthorizedRoot = fs.realpathSync(rawGameDir);
        targetPath = path.resolve(canonicalAuthorizedRoot, "mods");
        expectedType = "dir";
        createIfMissing = true;
        break;
      }
      case "resourcePacksDir": {
        const rawGameDir = path.resolve(config.gameDir);
        if (!fs.existsSync(rawGameDir)) {
          fs.mkdirSync(rawGameDir, { recursive: true });
        }
        canonicalAuthorizedRoot = fs.realpathSync(rawGameDir);
        targetPath = path.resolve(canonicalAuthorizedRoot, "resourcepacks");
        expectedType = "dir";
        createIfMissing = true;
        break;
      }
      case "logsDir": {
        const rawUserData = path.resolve(getUserDataDir());
        if (!fs.existsSync(rawUserData)) {
          fs.mkdirSync(rawUserData, { recursive: true });
        }
        canonicalAuthorizedRoot = fs.realpathSync(rawUserData);
        targetPath = path.resolve(LauncherLogger.getLogsDir());
        expectedType = "dir";
        createIfMissing = true;
        break;
      }
      case "launcherLog": {
        const rawUserData = path.resolve(getUserDataDir());
        if (!fs.existsSync(rawUserData)) {
          fs.mkdirSync(rawUserData, { recursive: true });
        }
        canonicalAuthorizedRoot = fs.realpathSync(rawUserData);

        const rawLogsDir = path.resolve(LauncherLogger.getLogsDir());
        if (!fs.existsSync(rawLogsDir)) {
          throw new IpcValidationError("Launcher log file does not exist yet.");
        }
        const canonicalLogsDir = fs.realpathSync(rawLogsDir);
        if (!isPathWithinOrEqual(canonicalLogsDir, canonicalAuthorizedRoot)) {
          throw new IpcValidationError(
            `Refusing to authorize logs directory escaping userData: '${canonicalLogsDir}' is outside root '${canonicalAuthorizedRoot}'`,
          );
        }

        targetPath = path.resolve(LauncherLogger.getLogPath());
        expectedType = "file";
        missingErrorMessage = "Launcher log file does not exist yet.";
        break;
      }
      case "minecraftLog": {
        const rawGameDir = path.resolve(config.gameDir);
        if (!fs.existsSync(rawGameDir)) {
          throw new IpcValidationError(
            "Minecraft log (latest.log) not found. Launch Minecraft first to create it.",
          );
        }
        canonicalAuthorizedRoot = fs.realpathSync(rawGameDir);
        targetPath = path.resolve(
          canonicalAuthorizedRoot,
          "logs",
          "latest.log",
        );
        expectedType = "file";
        missingErrorMessage =
          "Minecraft log (latest.log) not found. Launch Minecraft first to create it.";
        break;
      }
      default:
        throw new IpcValidationError(
          `Unknown location '${locationId}'. Permitted locations: gameDir, modsDir, resourcePacksDir, logsDir, launcherLog, minecraftLog`,
        );
    }

    // Pre-creation: validate physical ancestry against authorized canonical root
    const existingAncestor = findExistingAncestor(targetPath);
    if (!fs.existsSync(existingAncestor)) {
      throw new IpcValidationError(
        `No existing ancestor for path: ${targetPath}`,
      );
    }
    const canonicalAncestor = fs.realpathSync(existingAncestor);
    if (
      id !== "gameDir" &&
      !isPathWithinOrEqual(canonicalAncestor, canonicalAuthorizedRoot)
    ) {
      throw new IpcValidationError(
        `Refusing to create or open path with escaping ancestor: '${canonicalAncestor}' is outside root '${canonicalAuthorizedRoot}'`,
      );
    }

    if (createIfMissing && !fs.existsSync(targetPath)) {
      fs.mkdirSync(targetPath, { recursive: true });
    }

    if (!fs.existsSync(targetPath)) {
      throw new IpcValidationError(
        missingErrorMessage || `Target location does not exist: ${targetPath}`,
      );
    }

    // Post-creation: canonicalize target path and reject escaping symlinks/junctions
    const canonicalTarget = fs.realpathSync(targetPath);
    if (
      id !== "gameDir" &&
      !isPathWithinOrEqual(canonicalTarget, canonicalAuthorizedRoot)
    ) {
      throw new IpcValidationError(
        `Refusing to open path escaping authorized root: '${canonicalTarget}' is outside root '${canonicalAuthorizedRoot}'`,
      );
    }

    const stat = fs.statSync(canonicalTarget);
    if (expectedType === "dir" && !stat.isDirectory()) {
      throw new IpcValidationError(
        `Expected directory at '${canonicalTarget}', but found non-directory.`,
      );
    }
    if (expectedType === "file" && !stat.isFile()) {
      throw new IpcValidationError(
        `Expected file at '${canonicalTarget}', but found non-file.`,
      );
    }

    // The result goes to Explorer or Notepad, which run outside a Store
    // package and can't see what Windows redirected into it.
    return toExternalPath(canonicalTarget);
  }

  // IPC Handlers: Utils
  registerSecureHandler("utils:getAppVersion", IpcSchemas.noArgs, () =>
    app.getVersion(),
  );
  registerSecureHandler("updates:check", IpcSchemas.noArgs, () =>
    launcherUpdateChecker.check(),
  );
  registerSecureHandler("updates:openStore", IpcSchemas.noArgs, async () => {
    if (!(process as { windowsStore?: boolean }).windowsStore) {
      throw new IpcValidationError(
        "Microsoft Store listing can only be opened from a Microsoft Store install.",
      );
    }
    await shell.openExternal(STORE_APP_URI);
    return STORE_APP_URI;
  });
  registerSecureHandler(
    "utils:openPath",
    IpcSchemas.openPath,
    async (_, targetPath) => {
      // 1. If web URL (http/https), validate and open externally. Never fall back to local opening.
      const isWindowsDrive = /^[a-zA-Z]:[\\/]/.test(targetPath);
      const hasUriScheme = /^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(targetPath);
      if (hasUriScheme && !isWindowsDrive) {
        const validUrl = validateWebUrl(targetPath);
        await shell.openExternal(validUrl);
        return validUrl;
      }

      // 2. Local path handling: only known launcher location identifiers are
      // accepted. Arbitrary renderer-supplied paths are refused outright so this
      // handler never probes or creates directories on their behalf.
      if (knownLocationIds.includes(targetPath as KnownLocationId)) {
        const resolved = resolveAndValidateKnownLocation(targetPath);
        await shell.openPath(resolved);
        return resolved;
      }

      throw new IpcValidationError(
        `Refusing to open unapproved path '${targetPath}'. Only validated web URLs and known launcher locations may be opened.`,
      );
    },
  );
  registerSecureHandler(
    "utils:openSourcePage",
    IpcSchemas.openSourcePage,
    async (_, url) => {
      await shell.openExternal(url);
      return url;
    },
  );
  registerSecureHandler(
    "utils:openKnownLocation",
    IpcSchemas.openKnownLocation,
    async (_, location) => {
      const targetPath = resolveAndValidateKnownLocation(location);
      await shell.openPath(targetPath);
      return targetPath;
    },
  );
  registerSecureHandler("utils:getLogPath", IpcSchemas.noArgs, () =>
    LauncherLogger.getLogPath(),
  );
  registerSecureHandler("utils:openLogsDir", IpcSchemas.noArgs, async () => {
    const logsDir = resolveAndValidateKnownLocation("logsDir");
    await shell.openPath(logsDir);
    return logsDir;
  });
  registerSecureHandler("utils:openLogFile", IpcSchemas.noArgs, async () => {
    const logPath = resolveAndValidateKnownLocation("launcherLog");
    await shell.openPath(logPath);
    return logPath;
  });
  registerSecureHandler("utils:getMinecraftLogPath", IpcSchemas.noArgs, () => {
    const config = ConfigManager.get();
    return path.join(config.gameDir, "logs", "latest.log");
  });
  registerSecureHandler(
    "utils:openMinecraftLog",
    IpcSchemas.noArgs,
    async () => {
      const latestLog = resolveAndValidateKnownLocation("minecraftLog");
      await shell.openPath(latestLog);
      return latestLog;
    },
  );

  // IPC Handlers: Config
  registerSecureHandler("config:get", IpcSchemas.noArgs, () =>
    toRendererSettingsDto(ConfigManager.get()),
  );
  registerSecureHandler(
    "config:set",
    IpcSchemas.configSet,
    async (event, newConfig) => {
      assertCanUpdateSettings(newConfig);

      // Privileged setting: javaPath
      if (
        newConfig.javaPath !== undefined &&
        newConfig.javaPath !== ConfigManager.get().javaPath &&
        newConfig.javaPath.trim() !== ""
      ) {
        const hasApproval = IpcBoundary.consumeApproval(
          "config:javaPath",
          newConfig.javaPath,
        );
        if (!hasApproval) {
          const confirmed = await IpcBoundary.confirmPrivilegedOperation(
            event,
            {
              title: "Custom Java",
              message: "Use a different Java?",
              detail: `Java program:\n${newConfig.javaPath}`,
              confirmButtonText: "Use it",
            },
          );
          if (!confirmed) {
            throw new UserCancelledError("You cancelled the change.");
          }
        }
      }

      // Privileged setting: privileged javaArgs
      if (
        newConfig.javaArgs !== undefined &&
        newConfig.javaArgs.trim() !== ""
      ) {
        const parsedArgs = parseJavaArgs(newConfig.javaArgs);
        const classification = classifyJavaArgs(parsedArgs);
        if (classification.hasLaunchTargetOverride) {
          throw new IpcValidationError(
            "These Java arguments aren't allowed because they change how Minecraft starts.",
          );
        }
        if (classification.isPrivileged) {
          const hasApproval = IpcBoundary.consumeApproval(
            "config:privilegedJavaArgs",
            newConfig.javaArgs,
          );
          if (!hasApproval) {
            const confirmed = await IpcBoundary.confirmPrivilegedOperation(
              event,
              {
                title: "Allow these Java arguments?",
                message:
                  "Some of these arguments can run other programs on your computer. Only allow them if the Lampas team asked you to.",
                detail: `Arguments that need your OK:\n${classification.privilegedReasons.join("\n")}\n\nAll arguments:\n${newConfig.javaArgs}`,
                confirmButtonText: "Allow",
              },
            );
            if (!confirmed) {
              throw new UserCancelledError("You cancelled the change.");
            }
          }
        }
      }

      // Recheck operation coordination after asynchronous approval
      assertCanUpdateSettings(newConfig);
      const updatedConfig = ConfigManager.set(newConfig);
      if (!updatedConfig.externalImages) cosmeticImageBroker.clear();
      return toRendererSettingsDto(updatedConfig);
    },
  );

  // Cosmetic images are brokered through main. The renderer never supplies a
  // user identity or remote URL, and disabled external images return before
  // any network request.
  registerSecureHandler("cosmetics:getAvatar", IpcSchemas.noArgs, () =>
    cosmeticImageBroker.getAvatar(),
  );
  registerSecureHandler(
    "cosmetics:getModIcon",
    IpcSchemas.cosmeticModId,
    (_event, id) => cosmeticImageBroker.getModIcon(id),
  );

  // IPC Handlers: Game Directory
  registerSecureHandler("gameDir:getStatus", IpcSchemas.noArgs, () =>
    GameDirectoryManager.getStatus(),
  );
  registerSecureHandler(
    "gameDir:browse",
    IpcSchemas.gameDirBrowse,
    async (event, defaultPath) => {
      if (!dialog?.showOpenDialog) {
        throw new IpcSecurityError(
          "Native dialog service unavailable; browse action denied fail-closed.",
        );
      }
      const snapshot = IpcBoundary.createApprovalSnapshot(event);
      const result = await dialog.showOpenDialog(snapshot.window, {
        title: "Choose a game folder",
        defaultPath: defaultPath || ConfigManager.get().gameDir,
        properties: ["openDirectory", "createDirectory"],
      });
      IpcBoundary.validateApprovalSnapshot(snapshot);
      if (!result.canceled && result.filePaths.length > 0) {
        for (const p of result.filePaths) {
          IpcBoundary.grantApproval("gameDir:target", p, {
            generation: snapshot.generation,
          });
        }
      }
      return { canceled: result.canceled, filePaths: result.filePaths };
    },
  );
  registerSecureHandler(
    "gameDir:validate",
    IpcSchemas.gameDirValidate,
    (_, targetPath, currentPath) => {
      // The validator drops a network currentPath. The configured folder is
      // main's own value, so it stands in and may be on a share.
      const config = ConfigManager.get();
      return GameDirectoryManager.validateTarget(
        targetPath,
        currentPath ?? (config.gameDirConfigured ? config.gameDir : undefined),
      );
    },
  );
  registerSecureHandler(
    "gameDir:configure",
    IpcSchemas.gameDirTarget,
    async (event, targetPath) => {
      OperationCoordinator.assertCanMutate("configure game directory");
      const hasApproval = IpcBoundary.consumeApproval(
        "gameDir:target",
        targetPath,
      );
      if (!hasApproval) {
        const confirmed = await IpcBoundary.confirmPrivilegedOperation(event, {
          title: "Game folder",
          message: "Use this game folder?",
          detail: `Minecraft and mods will be installed in:\n${targetPath}`,
          confirmButtonText: "Use this folder",
        });
        if (!confirmed) {
          throw new UserCancelledError("You cancelled choosing a game folder.");
        }
      }
      OperationCoordinator.assertCanMutate("configure game directory");
      const updated = await GameDirectoryManager.configureInitial(targetPath);
      return toRendererSettingsDto(updated);
    },
  );
  registerSecureHandler(
    "gameDir:move",
    IpcSchemas.gameDirTarget,
    async (event, targetPath) => {
      OperationCoordinator.assertCanMutate("move game directory");
      const hasApproval = IpcBoundary.consumeApproval(
        "gameDir:target",
        targetPath,
      );
      if (!hasApproval) {
        const confirmed = await IpcBoundary.confirmPrivilegedOperation(event, {
          title: "Game folder",
          message: "Move the game folder?",
          detail: `Everything will be moved to:\n${targetPath}`,
          confirmButtonText: "Move",
        });
        if (!confirmed) {
          throw new UserCancelledError("You cancelled the folder move.");
        }
      }
      OperationCoordinator.assertCanMutate("move game directory");
      const op = OperationCoordinator.acquire(
        "move",
        `Move installation to ${targetPath}`,
      );
      const throttledProgress =
        op.createThrottledProgress<DirectoryMoveProgress>(
          (progress) => safeSend("gameDir:moveProgress", progress),
          100,
          (p) => p.phase === "complete",
        );
      try {
        LauncherLogger.info(`Moving game installation to: ${targetPath}`);
        return await GameDirectoryManager.moveInstallation(
          targetPath,
          (progress) => {
            throttledProgress(progress);
          },
        );
      } finally {
        op.release();
      }
    },
  );

  registerSecureHandler(
    "gameDir:removeFiles",
    IpcSchemas.noArgs,
    async (event): Promise<GameFilesRemovalResultDto> => {
      OperationCoordinator.assertCanMutate("remove game files");
      const plan = await planGameFilesRemoval(
        ConfigManager.get().gameDir,
        getLauncherDefaultGameDirs(),
        ConfigManager.get().gameDirPreexistingEntries ?? [],
      );
      const size = formatBytesForDialog(plan.totalBytes);
      // In a folder the user chose, name exactly what goes, since generic
      // names like "config" or "logs" may be theirs.
      const shown = plan.entries.slice(0, 12).join(", ");
      const more =
        plan.entries.length > 12 ? ` and ${plan.entries.length - 12} more` : "";
      const scope = plan.isDefaultFolder
        ? "This deletes everything in the folder, including Minecraft, the Java runtime, mods, mod settings, resource packs, shader packs, screenshots, worlds, your server list, game options and logs."
        : `This is a folder you chose. Only these items are deleted: ${shown}${more}. ${plan.leftoverEntries.length} other item${plan.leftoverEntries.length === 1 ? " stays" : "s stay"}.`;
      const { confirmed, optionChecked: resetSettings } =
        await IpcBoundary.confirmPrivilegedOperationWithOption(event, {
          title: "Remove game files",
          message: `Remove ${size} of game files?`,
          detail: `Folder: ${plan.gameDir}\n\n${scope}\n\nPressing Play later downloads the game again.`,
          confirmButtonText: "Remove",
          checkboxLabel: "Also reset launcher settings and sign out",
        });
      if (!confirmed) {
        return {
          cancelled: true,
          gameDir: plan.gameDir,
          freedBytes: 0,
          removedEntries: 0,
          failedEntries: [],
          leftoverEntries: plan.leftoverEntries.length,
          folderRemoved: false,
          settingsReset: false,
        };
      }

      const op = OperationCoordinator.acquire(
        "remove",
        `Remove game files in ${plan.gameDir}`,
      );
      let result;
      try {
        // The dialog can stay open a while. Re-check the folder and delete
        // only what was confirmed and is still eligible now.
        const fresh = await planGameFilesRemoval(
          ConfigManager.get().gameDir,
          getLauncherDefaultGameDirs(),
          ConfigManager.get().gameDirPreexistingEntries ?? [],
        );
        if (
          fresh.gameDir !== plan.gameDir ||
          fresh.isDefaultFolder !== plan.isDefaultFolder
        ) {
          throw new GameFilesRemovalError(
            "The game folder changed while the dialog was open. Nothing was removed.",
          );
        }
        const confirmedEntries = new Set(plan.entries);
        LauncherLogger.info(`[Storage] Removing game files in ${plan.gameDir}`);
        result = await removeGameFiles({
          ...fresh,
          entries: fresh.entries.filter((e) => confirmedEntries.has(e)),
        });
      } finally {
        op.release();
      }
      for (const failure of result.failed) {
        LauncherLogger.warn(
          `[Storage] Couldn't remove ${failure.entry}: ${failure.message}`,
        );
      }
      LauncherLogger.info(
        `[Storage] Removed ${result.removedEntries.length} entries; ${result.failed.length} failed; ${result.leftoverEntries.length} left in place`,
      );

      // Local mods and shader packs are gone with their folders, and launching
      // without a sync would find no game, so clear those settings.
      const removed = new Set(
        result.removedEntries.map((e) => e.toLowerCase()),
      );
      const cleanup: Partial<LauncherConfig> = {};
      if (removed.has("mods")) cleanup.customClientMods = [];
      if (removed.has("shaderpacks")) cleanup.customShaderPacks = [];
      if (removed.has("resourcepacks")) cleanup.customResourcePacks = [];
      // A Store install that recreated an %APPDATA% folder would have its
      // writes redirected where the game can't see them, so it reinstalls
      // into the package's own folder instead.
      if (
        result.folderRemoved &&
        getStorePackageCacheDir() &&
        path.resolve(plan.gameDir) !== path.resolve(getDefaultGameDir())
      ) {
        cleanup.gameDir = getDefaultGameDir();
        cleanup.gameDirPreexistingEntries = [];
      }
      const noSyncTurnedOff =
        result.failed.length === 0 && Boolean(ConfigManager.get().noSync);
      if (noSyncTurnedOff) cleanup.noSync = false;
      if (Object.keys(cleanup).length > 0) ConfigManager.set(cleanup);

      // Leave settings alone after a partial failure, so the folder stays
      // configured and the user can retry.
      let settingsReset = false;
      let signOutWarning: string | undefined;
      if (resetSettings && result.failed.length === 0) {
        const logoutResult = LauncherAuth.logout();
        cosmeticImageBroker.clear();
        if (logoutResult && !logoutResult.success) {
          signOutWarning =
            logoutResult.error || "saved sign-in couldn't be deleted";
          LauncherLogger.warn(
            `[Storage] Sign-out cleanup incomplete: ${signOutWarning}`,
          );
        }
        ConfigManager.resetToDefaults();
        settingsReset = true;
      }

      return {
        cancelled: false,
        gameDir: plan.gameDir,
        freedBytes: result.failed.length === 0 ? plan.totalBytes : 0,
        removedEntries: result.removedEntries.length,
        failedEntries: result.failed.map((f) => f.entry),
        leftoverEntries: result.leftoverEntries.length,
        folderRemoved: result.folderRemoved,
        settingsReset,
        settingsResetSkipped: resetSettings && !settingsReset,
        signOutWarning,
        noSyncTurnedOff: noSyncTurnedOff && !settingsReset,
      };
    },
  );

  // IPC Handlers: Auth
  registerSecureHandler("auth:login", IpcSchemas.noArgs, async () => {
    const res = await LauncherAuth.loginWithPortal();
    return { user: toRendererUserProfile(res.user)! };
  });
  registerSecureHandler("auth:logout", IpcSchemas.noArgs, () => {
    const result = LauncherAuth.logout();
    cosmeticImageBroker.clear();
    return result;
  });
  registerSecureHandler("auth:verify", IpcSchemas.noArgs, async () => {
    const res = await LauncherAuth.verifySession();
    return { valid: res.valid, user: toRendererUserProfile(res.user) };
  });
  registerSecureHandler("auth:refresh", IpcSchemas.noArgs, async () => {
    const res = await LauncherAuth.refreshSession();
    return { valid: res.valid, user: toRendererUserProfile(res.user) };
  });
  registerSecureHandler("auth:getStorageStatus", IpcSchemas.noArgs, () =>
    SessionManager.getStorageStatus(),
  );

  // IPC Handlers: Server presence. Portal credentials stay in the main process.
  registerSecureHandler("server:getStatus", IpcSchemas.noArgs, () =>
    ServerStatusClient.getStatus(),
  );

  // IPC Handlers: Sync & Repair
  registerSecureHandler("sync:start", IpcSchemas.noArgs, async () => {
    const op = OperationCoordinator.acquire("sync", "Modpack synchronization");
    const log = (level: "INFO" | "ERROR", message: string) => {
      const sanitized = LauncherLogger.sanitize(message);
      LauncherLogger.log(level, sanitized);
      logTransport?.push({
        timestamp: new Date().toLocaleTimeString(),
        level,
        message: sanitized,
      });
    };
    const throttledProgress = op.createThrottledProgress<SyncProgress>(
      (progress) => safeSend("sync:progress", progress),
      100,
      (p) =>
        p.status === "complete" || p.status === "error" || p.percent === 100,
    );
    try {
      log(
        "INFO",
        "[Sync] Starting modpack integrity verification and synchronization...",
      );
      return await LauncherSync.syncClient((progress) => {
        if (progress.message) {
          log(
            progress.status === "error" ? "ERROR" : "INFO",
            `[Sync] ${progress.message}`,
          );
        }
        throttledProgress(progress);
      });
    } catch (error) {
      log(
        "ERROR",
        `[Sync] Verification failed: ${error instanceof Error ? error.message : String(error)}`,
      );
      throw error;
    } finally {
      logTransport?.flushSession();
      op.release();
    }
  });
  registerSecureHandler("sync:repair", IpcSchemas.noArgs, async () => {
    const op = OperationCoordinator.acquire(
      "repair",
      "Full installation repair",
    );
    const throttledProgress = op.createThrottledProgress<SyncProgress>(
      (progress) => safeSend("sync:progress", progress),
      100,
      (p) =>
        p.status === "complete" || p.status === "error" || p.percent === 100,
    );
    try {
      LauncherLogger.info("Starting full installation repair...");
      return await LauncherSync.repairInstallation(
        (progress) => throttledProgress(progress),
        (log) => {
          LauncherLogger.log(log.level, log.message);
          logTransport?.push(log);
        },
      );
    } finally {
      op.release();
    }
  });
  registerSecureHandler("sync:getModCatalog", IpcSchemas.noArgs, () =>
    LauncherSync.getModCatalog().catch((error) => {
      throw modCatalogAccessError(error);
    }),
  );
  registerSecureHandler("sync:getInstalledRuntime", IpcSchemas.noArgs, () => {
    const config = ConfigManager.get();
    const releasePath = path.join(config.gameDir, ".lampas", "release.json");
    const statePath = path.join(config.gameDir, ".lampas", "installation.json");
    if (fs.existsSync(releasePath) && fs.existsSync(statePath)) {
      try {
        const release = JSON.parse(fs.readFileSync(releasePath, "utf-8"));
        const state = JSON.parse(fs.readFileSync(statePath, "utf-8"));
        if (
          !state ||
          typeof state !== "object" ||
          !state.version ||
          typeof state.version !== "string"
        ) {
          return null;
        }
        if (
          !release ||
          typeof release !== "object" ||
          !release.version ||
          typeof release.version !== "string"
        ) {
          return null;
        }
        if (state.version !== release.version) {
          return null;
        }
        if (
          state.syncGeneration &&
          release.syncGeneration &&
          state.syncGeneration !== release.syncGeneration
        ) {
          return null;
        }
        if (release?.minecraft && release?.loader?.version) {
          return {
            version: release.version,
            minecraft: release.minecraft,
            loader: {
              type: release.loader.type || "fabric",
              version: release.loader.version,
            },
            launch: release.launch,
          };
        }
      } catch {}
    }
    return null;
  });

  // IPC Handlers: Mods
  registerSecureHandler(
    "mods:browseAndAdd",
    IpcSchemas.noArgs,
    async (event) => {
      OperationCoordinator.assertCanMutate("add client mods");
      if (!dialog?.showOpenDialog) {
        throw new IpcSecurityError(
          "Native dialog service unavailable; file selection denied fail-closed.",
        );
      }
      const snapshot = IpcBoundary.createApprovalSnapshot(event);
      const result = await dialog.showOpenDialog(snapshot.window, {
        title: "Add mods",
        filters: [{ name: "Minecraft mods", extensions: ["jar"] }],
        properties: ["openFile", "multiSelections"],
      });
      IpcBoundary.validateApprovalSnapshot(snapshot);
      OperationCoordinator.assertCanMutate("add client mods");
      if (
        result.canceled ||
        !result.filePaths ||
        result.filePaths.length === 0
      ) {
        return ClientModManager.list();
      }
      validateModPaths(result.filePaths);
      for (const p of result.filePaths) {
        IpcBoundary.grantApproval("mod:import", p, {
          generation: snapshot.generation,
        });
      }
      for (const p of result.filePaths) {
        if (!IpcBoundary.consumeApproval("mod:import", p)) {
          throw new IpcSecurityError(
            "Mod import approval was invalidated or expired.",
          );
        }
      }
      return ClientModManager.add(result.filePaths);
    },
  );
  registerSecureHandler(
    "mods:addPaths",
    IpcSchemas.modPaths,
    async (event, paths) => {
      OperationCoordinator.assertCanMutate("add client mods");
      validateModPaths(paths);
      const unapproved: string[] = [];
      for (const p of paths) {
        if (!IpcBoundary.consumeApproval("mod:import", p)) {
          unapproved.push(p);
        }
      }
      if (unapproved.length > 0) {
        const confirmed = await IpcBoundary.confirmPrivilegedOperation(event, {
          title: "Add mods",
          message: "Add these mods?",
          detail: unapproved.join("\n"),
          confirmButtonText: "Add",
        });
        if (!confirmed) {
          throw new UserCancelledError("You cancelled adding mods.");
        }
        OperationCoordinator.assertCanMutate("add client mods");
      }
      return ClientModManager.add(paths);
    },
  );
  registerSecureHandler(
    "mods:setOfficialEnabled",
    IpcSchemas.officialModToggle,
    async (_, id, enabled) => {
      OperationCoordinator.assertCanMutate("toggle official mod");
      if (!enabled) {
        const catalog = await LauncherSync.getModCatalog();
        const mod = catalog.find((m) => m.id === id && m.source === "official");
        if (!mod) {
          throw new ModPolicyError(
            "Couldn't check the pack's mod list. Press Check files, then try again.",
          );
        }
        if (mod.canDisable !== true) {
          throw new ModPolicyError(
            "This mod is required and can't be turned off.",
          );
        }
      }
      return ClientModManager.setOfficialEnabled(id, enabled);
    },
  );
  registerSecureHandler(
    "mods:setCustomEnabled",
    IpcSchemas.customModToggle,
    (_, filename, enabled) => {
      OperationCoordinator.assertCanMutate("toggle custom mod");
      return ClientModManager.setEnabled(filename, enabled);
    },
  );
  registerSecureHandler(
    "mods:removeCustom",
    IpcSchemas.customModFilename,
    (_, filename) => {
      OperationCoordinator.assertCanMutate("remove custom mod");
      return ClientModManager.remove(filename);
    },
  );

  // IPC Handlers: Shader packs
  registerSecureHandler(
    "shaders:browseAndAdd",
    IpcSchemas.noArgs,
    async (event) => {
      OperationCoordinator.assertCanMutate("add shader packs");
      if (!dialog?.showOpenDialog) {
        throw new IpcSecurityError(
          "Native dialog service unavailable; file selection denied fail-closed.",
        );
      }
      const snapshot = IpcBoundary.createApprovalSnapshot(event);
      const result = await dialog.showOpenDialog(snapshot.window, {
        title: "Add shader packs",
        filters: [{ name: "Shader packs", extensions: ["zip"] }],
        properties: ["openFile", "multiSelections"],
      });
      IpcBoundary.validateApprovalSnapshot(snapshot);
      OperationCoordinator.assertCanMutate("add shader packs");
      if (
        result.canceled ||
        !result.filePaths ||
        result.filePaths.length === 0
      ) {
        return ShaderPackManager.list();
      }
      validateShaderPackPaths(result.filePaths);
      for (const p of result.filePaths) {
        IpcBoundary.grantApproval("shaderpack:import", p, {
          generation: snapshot.generation,
        });
      }
      for (const p of result.filePaths) {
        if (!IpcBoundary.consumeApproval("shaderpack:import", p)) {
          throw new IpcSecurityError(
            "Shader pack import approval was invalidated or expired.",
          );
        }
      }
      return ShaderPackManager.add(result.filePaths);
    },
  );
  registerSecureHandler(
    "shaders:addPaths",
    IpcSchemas.shaderPackPaths,
    async (event, paths) => {
      OperationCoordinator.assertCanMutate("add shader packs");
      validateShaderPackPaths(paths);
      const unapproved: string[] = [];
      for (const p of paths) {
        if (!IpcBoundary.consumeApproval("shaderpack:import", p)) {
          unapproved.push(p);
        }
      }
      if (unapproved.length > 0) {
        const confirmed = await IpcBoundary.confirmPrivilegedOperation(event, {
          title: "Add shader packs",
          message: "Add these shader packs?",
          detail: unapproved.join("\n"),
          confirmButtonText: "Add",
        });
        if (!confirmed) {
          throw new UserCancelledError("You cancelled adding shader packs.");
        }
        OperationCoordinator.assertCanMutate("add shader packs");
      }
      return ShaderPackManager.add(paths);
    },
  );
  registerSecureHandler(
    "shaders:remove",
    IpcSchemas.shaderPackFilename,
    (_, filename) => {
      OperationCoordinator.assertCanMutate("remove shader pack");
      return ShaderPackManager.remove(filename);
    },
  );

  // IPC Handlers: Resource packs
  registerSecureHandler("resourcePacks:list", IpcSchemas.noArgs, () =>
    ResourcePackManager.list(),
  );
  registerSecureHandler(
    "resourcePacks:browseAndAdd",
    IpcSchemas.noArgs,
    async (event) => {
      OperationCoordinator.assertCanMutate("add resource packs");
      if (!dialog?.showOpenDialog) {
        throw new IpcSecurityError(
          "Native dialog service unavailable; file selection denied fail-closed.",
        );
      }
      const snapshot = IpcBoundary.createApprovalSnapshot(event);
      const result = await dialog.showOpenDialog(snapshot.window, {
        title: "Add resource packs",
        filters: [{ name: "Resource packs", extensions: ["zip"] }],
        properties: ["openFile", "multiSelections"],
      });
      IpcBoundary.validateApprovalSnapshot(snapshot);
      OperationCoordinator.assertCanMutate("add resource packs");
      if (
        result.canceled ||
        !result.filePaths ||
        result.filePaths.length === 0
      ) {
        return ResourcePackManager.list();
      }
      validateResourcePackPaths(result.filePaths);
      for (const p of result.filePaths) {
        IpcBoundary.grantApproval("resourcepack:import", p, {
          generation: snapshot.generation,
        });
      }
      for (const p of result.filePaths) {
        if (!IpcBoundary.consumeApproval("resourcepack:import", p)) {
          throw new IpcSecurityError(
            "Resource pack import approval was invalidated or expired.",
          );
        }
      }
      return ResourcePackManager.add(result.filePaths);
    },
  );
  registerSecureHandler(
    "resourcePacks:addPaths",
    IpcSchemas.resourcePackPaths,
    async (event, paths) => {
      OperationCoordinator.assertCanMutate("add resource packs");
      validateResourcePackPaths(paths);
      const unapproved: string[] = [];
      for (const p of paths) {
        if (!IpcBoundary.consumeApproval("resourcepack:import", p)) {
          unapproved.push(p);
        }
      }
      if (unapproved.length > 0) {
        const confirmed = await IpcBoundary.confirmPrivilegedOperation(event, {
          title: "Add resource packs",
          message: "Add these resource packs?",
          detail: unapproved.join("\n"),
          confirmButtonText: "Add",
        });
        if (!confirmed) {
          throw new UserCancelledError("You cancelled adding resource packs.");
        }
        OperationCoordinator.assertCanMutate("add resource packs");
      }
      return ResourcePackManager.add(paths);
    },
  );
  registerSecureHandler(
    "resourcePacks:setEnabled",
    IpcSchemas.resourcePackToggle,
    (_, filename, enabled) => {
      OperationCoordinator.assertCanMutate("toggle resource pack");
      return ResourcePackManager.setEnabled(filename, enabled);
    },
  );
  registerSecureHandler(
    "resourcePacks:remove",
    IpcSchemas.resourcePackFilename,
    (_, filename) => {
      OperationCoordinator.assertCanMutate("remove resource pack");
      return ResourcePackManager.remove(filename);
    },
  );

  // IPC Handlers: Game
  // Checked before Play syncs the pack, so a player who can't launch isn't
  // made to download it first. game:launch checks again.
  registerSecureHandler(
    "game:checkReady",
    IpcSchemas.noArgs,
    async (): Promise<LaunchReadiness> => {
      const refreshed = await LauncherAuth.refreshSession();
      if (!refreshed.valid || !refreshed.user) {
        return {
          ready: false,
          reason: "login",
          message: LAUNCH_SIGN_IN_MESSAGES.login,
        };
      }
      const identity = resolveLaunchIdentity(
        refreshed.user,
        ConfigManager.get().minecraftAccessToken,
      );
      if (!identity.ok) {
        return {
          ready: false,
          reason: identity.reason,
          message: LAUNCH_SIGN_IN_MESSAGES[identity.reason],
        };
      }
      return { ready: true };
    },
  );
  registerSecureHandler("game:launch", IpcSchemas.noArgs, async () => {
    const op = OperationCoordinator.acquire("launch", "Launch Minecraft");
    cancelCloseAfterGameStart();
    try {
      const refreshed = await LauncherAuth.refreshSession();
      if (!refreshed.valid || !refreshed.user) {
        throw new AuthRequiredError(LAUNCH_SIGN_IN_MESSAGES.login);
      }
      const user = refreshed.user;
      LauncherLogger.info("Initiating authenticated game launch");
      const onGameStarted = createGameStartWatcher(scheduleCloseAfterGameStart);
      return await GameRunner.launchGame(
        user,
        (log) => {
          logTransport?.push(log);
          onGameStarted(log);
        },
        (code) => {
          cancelCloseAfterGameStart();
          logTransport?.flushSession();
          LauncherLogger.info(`Minecraft process exited with code ${code}`);
          sendGameExit(code);
        },
        undefined,
      );
    } finally {
      op.release();
    }
  });
  registerSecureHandler("game:kill", IpcSchemas.noArgs, async () => {
    LauncherLogger.warn("Game kill request received from user.");
    await GameRunner.killGame();
  });
  registerSecureHandler("game:isRunning", IpcSchemas.noArgs, async () => {
    const adopted = await adoptionSettled;
    if (
      adopted &&
      !adoptionAnnounced &&
      GameRunner.getAdoptedPid() === adopted.pid
    ) {
      adoptionAnnounced = true;
      logTransport?.push({
        timestamp: new Date().toLocaleTimeString(),
        level: "INFO",
        message: `Minecraft is still running from a previous launcher session (process ${adopted.pid}). Live game output is unavailable; use the Minecraft Log button to view it.`,
      });
    }
    return GameRunner.isGameRunning();
  });

  if (process.argv.includes("--smoke-test")) {
    const runSmokeCheck = async () => {
      try {
        if (!mainWindow) throw new Error("Main window was not created");
        if (mainWindow.webContents.isLoading()) {
          await new Promise<void>((resolve) => {
            mainWindow?.webContents.once("did-finish-load", () => resolve());
          });
        }
        const hasBridge = await mainWindow.webContents.executeJavaScript(
          "Boolean(window.lampas && window.lampas.utils && typeof window.lampas.utils.getAppVersion === 'function')",
        );
        if (!hasBridge) {
          throw new Error(
            "window.lampas or window.lampas.utils.getAppVersion is undefined in renderer context",
          );
        }
        LauncherLogger.info(
          "[Smoke Test] Renderer & preload verification round-trip passed",
        );
        const smokeJava = process.argv
          .find((argument) => argument.startsWith("--smoke-java="))
          ?.slice("--smoke-java=".length);
        if (smokeJava) {
          if (!path.isAbsolute(smokeJava))
            throw new Error("Smoke Java path must be absolute");
          const { JavaRuntimeManager } = await import("./java-runtime");
          if (
            ((await JavaRuntimeManager.checkJavaVersion(smokeJava)) || 0) < 25
          )
            throw new Error("Packaged Java 25 subprocess probe failed");
          LauncherLogger.info(
            "[Smoke Test] Java 25 subprocess verification passed",
          );
        }

        // Real Electron adversarial boundary checks
        const adversarialCheck = await mainWindow.webContents
          .executeJavaScript(`
          (async () => {
            // 1. Node integration disabled
            if (typeof require !== 'undefined' || typeof process !== 'undefined' || typeof Buffer !== 'undefined') {
              return { passed: false, reason: "Node integration leaked into renderer" };
            }
            // 2. Raw IPC not leaked on global
            if (typeof window.ipcRenderer !== 'undefined' || typeof window.electron !== 'undefined') {
              return { passed: false, reason: "Raw Electron IPC leaked into renderer" };
            }
            // 3. Unknown settings field rejected
            let rejectedSchema = false;
            try {
              await window.lampas.config.set({ maliciousField: "attack" });
            } catch (err) {
              if (err && err.message && err.message.includes("Unknown or unauthorized settings field")) {
                rejectedSchema = true;
              }
            }
            if (!rejectedSchema) {
              return { passed: false, reason: "Adversarial schema config:set did not reject malicious field" };
            }
            // 4. Arbitrary local path open rejected
            let rejectedPath = false;
            try {
              await window.lampas.utils.openPath("C:\\\\\\\\Windows\\\\\\\\System32\\\\\\\\cmd.exe");
            } catch (err) {
              if (err && err.message && (err.message.includes("Refusing to open unapproved path") || err.message.includes("unapproved path") || err.message.includes("Security violation") || err.message.includes("Invalid path"))) {
                rejectedPath = true;
              }
            }
            if (!rejectedPath) {
              return { passed: false, reason: "Adversarial openPath did not reject arbitrary local path" };
            }
            // 5. Native permission query rejected
            try {
              const perm = await navigator.permissions.query({ name: 'geolocation' });
              if (perm.state !== 'denied') {
                return { passed: false, reason: "Expected permission state to be 'denied', got " + perm.state };
              }
            } catch (permErr) {
              return { passed: false, reason: "Permission query threw exception instead of returning denied: " + (permErr && permErr.message) };
            }

            // 6. Auth storage status verification
            const storageStatus = await window.lampas.auth.getStorageStatus();
            if (!storageStatus || typeof storageStatus.sessionOnly !== 'boolean' || !storageStatus.backend) {
              return { passed: false, reason: "getStorageStatus did not return valid AuthStorageStatusDto: " + JSON.stringify(storageStatus) };
            }
            let rejectedSource = false;
            try { await window.lampas.utils.openSourcePage('file:///lampas-security-sentinel'); }
            catch { rejectedSource = true; }
            if (!rejectedSource) return { passed: false, reason: 'Local source link was accepted' };
            const originalPortal = (await window.lampas.config.get()).portalUrl;
            let rejectedPortal = false;
            try { await window.lampas.config.set({ portalUrl: 'https://unapproved.example.invalid' }); }
            catch { rejectedPortal = true; }
            if (!rejectedPortal || (await window.lampas.config.get()).portalUrl !== originalPortal) {
              return { passed: false, reason: 'Renderer changed the credential destination' };
            }
            return { passed: true };
          })()
        `);

        if (!adversarialCheck || !adversarialCheck.passed) {
          throw new Error(
            `Adversarial boundary check failed: ${adversarialCheck?.reason || "unknown"}`,
          );
        }
        const approvedDocument = mainWindow.webContents.getURL();
        const foreignWindow = new BrowserWindow({
          show: false,
          webPreferences: {
            preload: path.join(__dirname, "preload.js"),
            contextIsolation: true,
            nodeIntegration: false,
            sandbox: true,
          },
        });
        try {
          await foreignWindow.loadURL(approvedDocument);
          const denied = await foreignWindow.webContents
            .executeJavaScript(`(async () => {
            if (!window.lampas) return false;
            try { await window.lampas.config.get(); return false; } catch { return true; }
          })()`);
          if (!denied)
            throw new Error("A foreign Electron window invoked privileged IPC");
        } finally {
          foreignWindow.destroy();
        }
        await mainWindow.webContents.executeJavaScript(
          "location.href = 'https://unapproved.example.invalid/security-smoke'",
        );
        await new Promise((resolve) => setTimeout(resolve, 100));
        if (mainWindow.webContents.getURL() !== approvedDocument)
          throw new Error(
            "Packaged application navigated away from its approved document",
          );
        LauncherLogger.info(
          "[Smoke Test] Real Electron adversarial boundary checks passed",
        );
        console.log(
          "[Smoke Test] Real Electron adversarial boundary checks passed",
        );
      } catch (smokeErr: any) {
        console.error(
          `[Smoke Test] Verification failed: ${smokeErr?.message || smokeErr}`,
        );
        LauncherLogger.error(
          `[Smoke Test] Verification failed: ${smokeErr?.message || smokeErr}`,
        );
        process.exitCode = 1;
      } finally {
        LauncherLogger.info(
          "[Smoke Test] All handlers registered; initiating graceful shutdown",
        );
        setTimeout(() => {
          app.quit();
        }, 100);
      }
    };
    setTimeout(runSmokeCheck, 400);
  }

  app.on("child-process-gone", (_event, details) => {
    LauncherLogger.error(
      `[Process Crash] ${details.type} process gone (${details.reason}, exitCode: ${details.exitCode})`,
    );
    if (details.type === "GPU" && mainWindow && !mainWindow.isDestroyed()) {
      mainWindow.webContents.invalidate();
    }
  });
});

app.on("window-all-closed", () => {
  // Moving to the tray destroys the only window; the launcher keeps running.
  if (launcherTray) return;
  if (process.platform !== "darwin") {
    app.quit();
  }
});

let isQuitting = false;
app.on("before-quit", async (event) => {
  if (isQuitting) return;
  event.preventDefault();
  isQuitting = true;
  destroyLauncherTray();
  LauncherAuth.cancelLogin();
  GameRunner.releaseForShutdown();
  try {
    await Promise.race([
      Promise.all([
        LauncherLogger.close(),
        logTransport
          ? Promise.resolve(logTransport.close())
          : Promise.resolve(),
      ]),
      new Promise((resolve) => setTimeout(resolve, 3000)),
    ]);
  } catch (err: any) {
    process.stderr.write(`[Shutdown Error] ${err?.message || err}\n`);
  } finally {
    for (const win of BrowserWindow.getAllWindows()) {
      if (!win.isDestroyed()) {
        win.destroy();
      }
    }
    app.quit();
  }
});

function formatBytesForDialog(bytes: number): string {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  if (bytes >= 1024 ** 2) return `${Math.round(bytes / 1024 ** 2)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}
