import * as os from "node:os";
import { LauncherLogger } from "./logger";
import { fetchWithRedirectPolicy } from "./transport-policy";
import { readResponseBytes } from "./transfer-limits";
import type { LauncherUpdateInfo } from "./types";

const RELEASES_API =
  "https://api.github.com/repos/justbecauseph/lampas-launcher/releases/latest";
const RELEASE_PAGE_PREFIX =
  "https://github.com/justbecauseph/lampas-launcher/releases/";
const DOWNLOAD_PREFIX =
  "https://github.com/justbecauseph/lampas-launcher/releases/download/";

export const STORE_PRODUCT_ID = "9P9WWSV7L7RS";
export const STORE_APP_URI = `ms-windows-store://pdp/?ProductId=${STORE_PRODUCT_ID}`;
const STORE_PACKAGE_IDENTITY_PREFIX = "59450PUPProgGuild.LampasLauncher_";
const STORE_CATALOG_API = `https://displaycatalog.mp.microsoft.com/v7.0/products?bigIds=${STORE_PRODUCT_ID}&market=US&languages=en-US`;

/** GitHub allows 60 anonymous requests an hour; one every few hours is plenty. */
const CHECK_INTERVAL_MS = 6 * 60 * 60 * 1000;
const MAX_RESPONSE_BYTES = 512 * 1024;
const REQUEST_TIMEOUT_MS = 15_000;

type Semver = [number, number, number];

export function parseSemver(raw: unknown): Semver | null {
  if (typeof raw !== "string") return null;
  const match = /^v?(\d{1,6})\.(\d{1,6})\.(\d{1,6})$/.exec(raw.trim());
  return match ? [Number(match[1]), Number(match[2]), Number(match[3])] : null;
}

function isNewer(candidate: Semver, current: Semver): boolean {
  for (let i = 0; i < 3; i++) {
    if (candidate[i] !== current[i]) return candidate[i] > current[i];
  }
  return false;
}

/** The build a player on this platform should download, if published. */
function pickAssetPattern(
  platform: NodeJS.Platform,
  portable: boolean,
): RegExp | null {
  if (platform === "win32")
    return portable
      ? /^LampasLauncher-[\d.]+-Windows\.exe$/
      : /^LampasLauncher-Setup-[\d.]+\.exe$/;
  if (platform === "linux") return /^LampasLauncher-[\d.]+-Linux\.AppImage$/;
  return null;
}

/**
 * Turns an untrusted GitHub "latest release" payload into update info. Only
 * URLs under this repository's releases are ever returned, so the renderer
 * can open them without being able to point the launcher elsewhere.
 */
export function interpretLatestRelease(
  payload: unknown,
  currentVersion: string,
  platform: NodeJS.Platform = process.platform,
  // electron-builder sets this when running the portable Windows build.
  portable = Boolean(process.env.PORTABLE_EXECUTABLE_FILE),
): LauncherUpdateInfo | null {
  if (!payload || typeof payload !== "object") return null;
  const release = payload as Record<string, unknown>;
  if (release.draft === true || release.prerelease === true) return null;

  const latest = parseSemver(release.tag_name);
  const current = parseSemver(currentVersion);
  if (!latest || !current || !isNewer(latest, current)) return null;

  const releaseUrl =
    typeof release.html_url === "string" &&
    release.html_url.startsWith(RELEASE_PAGE_PREFIX)
      ? release.html_url
      : `${RELEASE_PAGE_PREFIX}latest`;

  let downloadUrl = releaseUrl;
  const pattern = pickAssetPattern(platform, portable);
  if (pattern && Array.isArray(release.assets)) {
    for (const asset of release.assets) {
      if (!asset || typeof asset !== "object") continue;
      const { name, browser_download_url: url } = asset as Record<
        string,
        unknown
      >;
      if (
        typeof name === "string" &&
        pattern.test(name) &&
        typeof url === "string" &&
        url.startsWith(DOWNLOAD_PREFIX)
      ) {
        downloadUrl = url;
        break;
      }
    }
  }

  return {
    version: latest.join("."),
    releaseUrl,
    downloadUrl,
    source: "github",
  };
}

/** Extracts [major, minor, patch] from a Store PackageFullName for this app. */
export function parseStorePackageVersion(
  packageFullName: unknown,
): Semver | null {
  if (
    typeof packageFullName !== "string" ||
    !packageFullName.startsWith(STORE_PACKAGE_IDENTITY_PREFIX)
  ) {
    return null;
  }
  const parts = packageFullName.split("_");
  if (parts.length < 2) return null;
  const match = /^(\d{1,6})\.(\d{1,6})\.(\d{1,6})(?:\.(\d{1,6}))?$/.exec(
    parts[1].trim(),
  );
  return match ? [Number(match[1]), Number(match[2]), Number(match[3])] : null;
}

/** Decodes a packed 64-bit Windows version (16 bits per part) into [major, minor, build]. */
export function decodeWindowsPackedVersion(raw: unknown): Semver | null {
  if (typeof raw !== "number" || !Number.isSafeInteger(raw) || raw < 0) {
    return null;
  }
  const v = BigInt(raw);
  return [
    Number((v >> 48n) & 0xffffn),
    Number((v >> 32n) & 0xffffn),
    Number((v >> 16n) & 0xffffn),
  ];
}

function mapNodeArchToStore(arch: string): string | null {
  if (arch === "x64") return "x64";
  if (arch === "arm64") return "arm64";
  if (arch === "ia32") return "x86";
  return null;
}

/**
 * Turns an untrusted Microsoft Store Display Catalog payload into update info
 * for this product, filtering by installable SKUs, architecture, and OS minVersion.
 */
export function interpretStoreCatalog(
  payload: unknown,
  currentVersion: string,
  arch: string = process.arch,
  osRelease: string = os.release(),
): LauncherUpdateInfo | null {
  const current = parseSemver(currentVersion);
  if (!current || !payload || typeof payload !== "object") return null;

  const products = (payload as Record<string, unknown>).Products;
  if (!Array.isArray(products)) return null;

  const targetId = STORE_PRODUCT_ID.toLowerCase();
  const product = products.find(
    (item): item is Record<string, unknown> =>
      Boolean(item) &&
      typeof item === "object" &&
      typeof (item as Record<string, unknown>).ProductId === "string" &&
      ((item as Record<string, unknown>).ProductId as string).toLowerCase() ===
        targetId,
  );
  if (!product) return null;

  const skus = product.DisplaySkuAvailabilities;
  if (!Array.isArray(skus)) return null;

  const storeArch = mapNodeArchToStore(arch);
  const currentOs = parseSemver(osRelease);
  let best: Semver | null = null;

  for (const entry of skus) {
    if (!entry || typeof entry !== "object") continue;
    const skuEntry = entry as Record<string, unknown>;
    const availabilities = skuEntry.Availabilities;
    if (!Array.isArray(availabilities)) continue;

    const installable = availabilities.some((avail) => {
      if (!avail || typeof avail !== "object") return false;
      const actions = (avail as Record<string, unknown>).Actions;
      return (
        Array.isArray(actions) &&
        actions.some((a) => a === "Purchase" || a === "Fulfill")
      );
    });
    if (!installable) continue;

    const sku = skuEntry.Sku;
    if (!sku || typeof sku !== "object") continue;
    const props = (sku as Record<string, unknown>).Properties;
    if (!props || typeof props !== "object") continue;
    const packages = (props as Record<string, unknown>).Packages;
    if (!Array.isArray(packages)) continue;

    for (const pkg of packages) {
      if (!pkg || typeof pkg !== "object") continue;
      const pkgObj = pkg as Record<string, unknown>;
      const candidate = parseStorePackageVersion(pkgObj.PackageFullName);
      if (!candidate) continue;

      if (
        Array.isArray(pkgObj.Architectures) &&
        pkgObj.Architectures.length > 0
      ) {
        const archMatch = pkgObj.Architectures.some(
          (a) =>
            typeof a === "string" &&
            (a.toLowerCase() === "neutral" ||
              (storeArch !== null && a.toLowerCase() === storeArch)),
        );
        if (!archMatch) continue;
      } else {
        const nameParts =
          typeof pkgObj.PackageFullName === "string"
            ? pkgObj.PackageFullName.split("_")
            : [];
        const pkgArch = nameParts.length >= 3 ? nameParts[2].toLowerCase() : "";
        if (
          pkgArch !== "neutral" &&
          (storeArch === null || pkgArch !== storeArch)
        ) {
          continue;
        }
      }

      if (
        Array.isArray(pkgObj.PlatformDependencies) &&
        pkgObj.PlatformDependencies.length > 0
      ) {
        const desktopCompatible = pkgObj.PlatformDependencies.some((dep) => {
          if (!dep || typeof dep !== "object") return false;
          const depObj = dep as Record<string, unknown>;
          if (typeof depObj.PlatformName !== "string") return false;
          const platformName = depObj.PlatformName.toLowerCase();
          if (
            platformName !== "windows.desktop" &&
            platformName !== "windows.universal"
          ) {
            return false;
          }
          if (depObj.MinVersion === undefined || depObj.MinVersion === null) {
            return true;
          }
          const minVer = decodeWindowsPackedVersion(depObj.MinVersion);
          if (!minVer) return false;
          return !currentOs || !isNewer(minVer, currentOs);
        });
        if (!desktopCompatible) continue;
      }

      if (!best || isNewer(candidate, best)) {
        best = candidate;
      }
    }
  }

  if (!best || !isNewer(best, current)) return null;
  return {
    version: best.join("."),
    source: "store",
  };
}

export class LauncherUpdateChecker {
  private lastCheckedAt = 0;
  private lastResult: LauncherUpdateInfo | null = null;
  private inFlight: Promise<LauncherUpdateInfo | null> | null = null;

  constructor(
    private readonly currentVersion: () => string,
    private readonly now: () => number = Date.now,
    private readonly isWindowsStore: () => boolean = () =>
      Boolean((process as { windowsStore?: boolean }).windowsStore),
    private readonly arch: () => string = () => process.arch,
    private readonly osRelease: () => string = () => os.release(),
  ) {}

  /**
   * Returns the newer release, or null when up to date or unreachable. Results
   * are reused for a few hours so repeated calls never hit the rate limit.
   */
  check(): Promise<LauncherUpdateInfo | null> {
    if (
      this.lastCheckedAt &&
      this.now() - this.lastCheckedAt < CHECK_INTERVAL_MS
    ) {
      return Promise.resolve(this.lastResult);
    }
    if (!this.inFlight) {
      this.inFlight = this.fetchLatest().finally(() => {
        this.inFlight = null;
      });
    }
    return this.inFlight;
  }

  private async fetchLatest(): Promise<LauncherUpdateInfo | null> {
    try {
      const storeMode = this.isWindowsStore();
      const url = storeMode ? STORE_CATALOG_API : RELEASES_API;
      const response = await fetchWithRedirectPolicy(
        url,
        {
          headers: {
            Accept: storeMode
              ? "application/json"
              : "application/vnd.github+json",
            "User-Agent": "Lampas-Launcher",
          },
          signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
        },
        { kind: "release-check", maxRedirects: 0 },
      );
      if (!response.ok) {
        await response.body?.cancel().catch(() => undefined);
        throw new Error(
          `${storeMode ? "Microsoft Store" : "GitHub"} responded with HTTP ${response.status}`,
        );
      }
      const bytes = await readResponseBytes(
        response,
        MAX_RESPONSE_BYTES,
        undefined,
        storeMode
          ? "Microsoft Store catalog metadata"
          : "latest release metadata",
      );
      const payload = JSON.parse(new TextDecoder().decode(bytes));
      this.lastResult = storeMode
        ? interpretStoreCatalog(
            payload,
            this.currentVersion(),
            this.arch(),
            this.osRelease(),
          )
        : interpretLatestRelease(payload, this.currentVersion());
      this.lastCheckedAt = this.now();
      if (this.lastResult) {
        LauncherLogger.info(
          `[Updates] Lampas Launcher ${this.lastResult.version} is available (running ${this.currentVersion()}).`,
        );
      }
      return this.lastResult;
    } catch (error: any) {
      // Failures are retried on the next check; they never block the launcher.
      LauncherLogger.warn(
        `[Updates] Could not check for launcher updates: ${error?.message || error}`,
      );
      return null;
    }
  }
}
