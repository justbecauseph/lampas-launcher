import { describe, expect, mock, test } from "bun:test";
import * as os from "node:os";

mock.module("electron", () => ({
  app: { getPath: () => os.tmpdir() },
  shell: { openExternal: async () => undefined },
}));

const {
  interpretLatestRelease,
  interpretStoreCatalog,
  parseSemver,
  parseStorePackageVersion,
  decodeWindowsPackedVersion,
  LauncherUpdateChecker,
} = await import("../src/update-check");
const { validateTransportUrl } = await import("../src/transport-policy");

const DOWNLOAD =
  "https://github.com/justbecauseph/lampas-launcher/releases/download/v1.6.0";

function release(overrides: Record<string, unknown> = {}) {
  return {
    tag_name: "v1.6.0",
    draft: false,
    prerelease: false,
    html_url:
      "https://github.com/justbecauseph/lampas-launcher/releases/tag/v1.6.0",
    assets: [
      {
        name: "LampasLauncher-1.6.0-Linux.AppImage",
        browser_download_url: `${DOWNLOAD}/LampasLauncher-1.6.0-Linux.AppImage`,
      },
      {
        name: "LampasLauncher-1.6.0-Windows.exe",
        browser_download_url: `${DOWNLOAD}/LampasLauncher-1.6.0-Windows.exe`,
      },
      {
        name: "LampasLauncher-Setup-1.6.0.exe",
        browser_download_url: `${DOWNLOAD}/LampasLauncher-Setup-1.6.0.exe`,
      },
    ],
    ...overrides,
  };
}

describe("launcher update check", () => {
  test("parses plain and v-prefixed versions only", () => {
    expect(parseSemver("v1.5.2")).toEqual([1, 5, 2]);
    expect(parseSemver("1.10.0")).toEqual([1, 10, 0]);
    expect(parseSemver("v1.6.0-beta.1")).toBeNull();
    expect(parseSemver(undefined)).toBeNull();
  });

  test("offers the platform's build when a newer release exists", () => {
    expect(interpretLatestRelease(release(), "1.5.2", "win32", false)).toEqual({
      version: "1.6.0",
      releaseUrl:
        "https://github.com/justbecauseph/lampas-launcher/releases/tag/v1.6.0",
      downloadUrl: `${DOWNLOAD}/LampasLauncher-Setup-1.6.0.exe`,
      source: "github",
    });
    expect(
      interpretLatestRelease(release(), "1.5.2", "win32", true)?.downloadUrl,
    ).toBe(`${DOWNLOAD}/LampasLauncher-1.6.0-Windows.exe`);
    expect(
      interpretLatestRelease(release(), "1.5.2", "linux", false)?.downloadUrl,
    ).toBe(`${DOWNLOAD}/LampasLauncher-1.6.0-Linux.AppImage`);
    // No matching build (e.g. macOS) falls back to the release page.
    expect(
      interpretLatestRelease(release(), "1.5.2", "darwin", false)?.downloadUrl,
    ).toBe(
      "https://github.com/justbecauseph/lampas-launcher/releases/tag/v1.6.0",
    );
  });

  test("stays quiet when current, ahead, or the release is not final", () => {
    expect(interpretLatestRelease(release(), "1.6.0", "win32")).toBeNull();
    expect(interpretLatestRelease(release(), "1.7.0", "win32")).toBeNull();
    expect(
      interpretLatestRelease(release({ prerelease: true }), "1.5.2", "win32"),
    ).toBeNull();
    expect(
      interpretLatestRelease(release({ draft: true }), "1.5.2", "win32"),
    ).toBeNull();
    expect(interpretLatestRelease(null, "1.5.2", "win32")).toBeNull();
  });

  test("never returns URLs outside this repository's releases", () => {
    const hostile = release({
      html_url: "https://evil.example/releases/tag/v1.6.0",
      assets: [
        {
          name: "LampasLauncher-Setup-1.6.0.exe",
          browser_download_url: "https://evil.example/LampasLauncher.exe",
        },
      ],
    });
    const info = interpretLatestRelease(hostile, "1.5.2", "win32", false);
    expect(info?.releaseUrl).toBe(
      "https://github.com/justbecauseph/lampas-launcher/releases/latest",
    );
    expect(info?.downloadUrl).toBe(info?.releaseUrl);
  });

  test("release checks may only reach api.github.com or displaycatalog.mp.microsoft.com", () => {
    expect(() =>
      validateTransportUrl(
        "https://api.github.com/repos/justbecauseph/lampas-launcher/releases/latest",
        { kind: "release-check" },
      ),
    ).not.toThrow();
    expect(() =>
      validateTransportUrl(
        "https://displaycatalog.mp.microsoft.com/v7.0/products?bigIds=9P9WWSV7L7RS&market=US&languages=en-US",
        { kind: "release-check" },
      ),
    ).not.toThrow();
    for (const url of [
      "https://github.com/justbecauseph/lampas-launcher",
      "https://objects.githubusercontent.com/x",
      "https://dev.lampas.town/api/v1/channels/stable",
      "https://apps.microsoft.com/detail/9P9WWSV7L7RS",
      "http://api.github.com/repos/x",
      "http://displaycatalog.mp.microsoft.com/v7.0/products?bigIds=9P9WWSV7L7RS",
    ]) {
      expect(() =>
        validateTransportUrl(url, { kind: "release-check" }),
      ).toThrow();
    }
  });

  test("checks GitHub at most once per interval and survives failures", async () => {
    const originalFetch = globalThis.fetch;
    let calls = 0;
    let fail = true;
    globalThis.fetch = (async () => {
      calls++;
      if (fail) throw new Error("offline");
      return Response.json(release());
    }) as unknown as typeof fetch;

    let now = 1_000_000;
    const checker = new LauncherUpdateChecker(
      () => "1.5.2",
      () => now,
    );
    try {
      // Offline: no result, and the next call tries again.
      expect(await checker.check()).toBeNull();
      fail = false;
      const [a, b] = await Promise.all([checker.check(), checker.check()]);
      expect(a?.version).toBe("1.6.0");
      expect(b).toBe(a);
      expect(calls).toBe(2);

      now += 60 * 60 * 1000;
      await checker.check();
      expect(calls).toBe(2);

      now += 6 * 60 * 60 * 1000;
      await checker.check();
      expect(calls).toBe(3);
    } finally {
      globalThis.fetch = originalFetch;
    }
  });
});

function storeCatalog(overrides: Record<string, unknown> = {}) {
  return {
    Products: [
      {
        ProductId: "9P9WWSV7L7RS",
        DisplaySkuAvailabilities: [
          {
            Sku: {
              Properties: {
                Packages: [
                  {
                    PackageFullName:
                      "59450PUPProgGuild.LampasLauncher_1.5.3.0_x64__bdagfy06snw12",
                    Architectures: ["x64"],
                    PlatformDependencies: [
                      {
                        PlatformName: "Windows.Desktop",
                        MinVersion: 2814750705319936,
                      },
                    ],
                  },
                  {
                    PackageFullName:
                      "59450PUPProgGuild.LampasLauncher_1.11.0.0_x64__bdagfy06snw12",
                    Architectures: ["x64"],
                    PlatformDependencies: [
                      {
                        PlatformName: "Windows.Desktop",
                        MinVersion: 2814750931222528,
                      },
                    ],
                  },
                ],
              },
            },
            Availabilities: [{ Actions: ["Purchase", "Fulfill"] }],
          },
        ],
      },
    ],
    ...overrides,
  };
}

describe("Microsoft Store update check", () => {
  test("parses Store package full names for this app only", () => {
    expect(
      parseStorePackageVersion(
        "59450PUPProgGuild.LampasLauncher_1.11.0.0_x64__bdagfy06snw12",
      ),
    ).toEqual([1, 11, 0]);
    expect(
      parseStorePackageVersion(
        "OtherPublisher.OtherApp_2.0.0.0_x64__bdagfy06snw12",
      ),
    ).toBeNull();
    expect(
      parseStorePackageVersion("59450PUPProgGuild.LampasLauncher_bad_x64"),
    ).toBeNull();
  });

  test("decodes packed 64-bit Windows minVersion integers", () => {
    expect(decodeWindowsPackedVersion(2814750931222528)).toEqual([
      10, 0, 17763,
    ]);
    expect(decodeWindowsPackedVersion(2814750705319936)).toEqual([
      10, 0, 14316,
    ]);
    expect(decodeWindowsPackedVersion(-1)).toBeNull();
    expect(decodeWindowsPackedVersion("2814750931222528")).toBeNull();
  });

  test("returns highest installable Store version without downloadUrl or releaseUrl", () => {
    const result = interpretStoreCatalog(
      storeCatalog(),
      "1.10.0",
      "x64",
      "10.0.22631",
    );
    expect(result).toEqual({
      version: "1.11.0",
      source: "store",
    });
    expect(result?.downloadUrl).toBeUndefined();
    expect(result?.releaseUrl).toBeUndefined();
  });

  test("skips packages whose Windows.Desktop MinVersion is newer than the OS", () => {
    // 10.0.14393 cannot run 1.11.0.0 (requires 10.0.17763); only 1.5.3.0 applies.
    expect(
      interpretStoreCatalog(storeCatalog(), "1.5.2", "x64", "10.0.14393"),
    ).toEqual({
      version: "1.5.3",
      source: "store",
    });
    expect(
      interpretStoreCatalog(storeCatalog(), "1.5.3", "x64", "10.0.14393"),
    ).toBeNull();
  });

  test("filters by architecture, installable actions, and product identity", () => {
    expect(
      interpretStoreCatalog(storeCatalog(), "1.10.0", "arm64", "10.0.22631"),
    ).toBeNull();

    const neutralCatalog = storeCatalog({
      Products: [
        {
          ProductId: "9P9WWSV7L7RS",
          DisplaySkuAvailabilities: [
            {
              Sku: {
                Properties: {
                  Packages: [
                    {
                      PackageFullName:
                        "59450PUPProgGuild.LampasLauncher_1.12.0.0_neutral__bdagfy06snw12",
                      Architectures: ["neutral"],
                    },
                  ],
                },
              },
              Availabilities: [{ Actions: ["Fulfill"] }],
            },
          ],
        },
      ],
    });
    expect(
      interpretStoreCatalog(neutralCatalog, "1.11.0", "arm64", "10.0.22631"),
    ).toEqual({
      version: "1.12.0",
      source: "store",
    });

    const nonInstallable = storeCatalog({
      Products: [
        {
          ProductId: "9P9WWSV7L7RS",
          DisplaySkuAvailabilities: [
            {
              Sku: {
                Properties: {
                  Packages: [
                    {
                      PackageFullName:
                        "59450PUPProgGuild.LampasLauncher_2.0.0.0_x64__bdagfy06snw12",
                      Architectures: ["x64"],
                    },
                  ],
                },
              },
              Availabilities: [{ Actions: ["Details"] }],
            },
          ],
        },
      ],
    });
    expect(
      interpretStoreCatalog(nonInstallable, "1.10.0", "x64", "10.0.22631"),
    ).toBeNull();

    const wrongProduct = storeCatalog({
      Products: [
        {
          ProductId: "9OTHER000000",
          DisplaySkuAvailabilities: (
            storeCatalog().Products[0] as Record<string, unknown>
          ).DisplaySkuAvailabilities,
        },
      ],
    });
    expect(
      interpretStoreCatalog(wrongProduct, "1.10.0", "x64", "10.0.22631"),
    ).toBeNull();
  });

  test("fails closed on non-desktop PlatformDependencies, unparseable MinVersion, and missing Architectures", () => {
    const xboxOnly = storeCatalog({
      Products: [
        {
          ProductId: "9P9WWSV7L7RS",
          DisplaySkuAvailabilities: [
            {
              Sku: {
                Properties: {
                  Packages: [
                    {
                      PackageFullName:
                        "59450PUPProgGuild.LampasLauncher_2.0.0.0_x64__bdagfy06snw12",
                      Architectures: ["x64"],
                      PlatformDependencies: [
                        {
                          PlatformName: "Windows.Xbox",
                          MinVersion: 2814750705319936,
                        },
                      ],
                    },
                  ],
                },
              },
              Availabilities: [{ Actions: ["Purchase"] }],
            },
          ],
        },
      ],
    });
    expect(
      interpretStoreCatalog(xboxOnly, "1.10.0", "x64", "10.0.22631"),
    ).toBeNull();

    const universalPkg = storeCatalog({
      Products: [
        {
          ProductId: "9P9WWSV7L7RS",
          DisplaySkuAvailabilities: [
            {
              Sku: {
                Properties: {
                  Packages: [
                    {
                      PackageFullName:
                        "59450PUPProgGuild.LampasLauncher_1.11.0.0_x64__bdagfy06snw12",
                      Architectures: ["x64"],
                      PlatformDependencies: [
                        {
                          PlatformName: "Windows.Universal",
                          MinVersion: 2814750931222528,
                        },
                      ],
                    },
                  ],
                },
              },
              Availabilities: [{ Actions: ["Purchase"] }],
            },
          ],
        },
      ],
    });
    expect(
      interpretStoreCatalog(universalPkg, "1.10.0", "x64", "10.0.14393"),
    ).toBeNull();
    expect(
      interpretStoreCatalog(universalPkg, "1.10.0", "x64", "10.0.22631"),
    ).toEqual({
      version: "1.11.0",
      source: "store",
    });

    const badMinVersion = storeCatalog({
      Products: [
        {
          ProductId: "9P9WWSV7L7RS",
          DisplaySkuAvailabilities: [
            {
              Sku: {
                Properties: {
                  Packages: [
                    {
                      PackageFullName:
                        "59450PUPProgGuild.LampasLauncher_1.11.0.0_x64__bdagfy06snw12",
                      Architectures: ["x64"],
                      PlatformDependencies: [
                        {
                          PlatformName: "Windows.Desktop",
                          MinVersion: "bad",
                        },
                      ],
                    },
                  ],
                },
              },
              Availabilities: [{ Actions: ["Purchase"] }],
            },
          ],
        },
      ],
    });
    expect(
      interpretStoreCatalog(badMinVersion, "1.10.0", "x64", "10.0.22631"),
    ).toBeNull();

    const missingArchs = storeCatalog({
      Products: [
        {
          ProductId: "9P9WWSV7L7RS",
          DisplaySkuAvailabilities: [
            {
              Sku: {
                Properties: {
                  Packages: [
                    {
                      PackageFullName:
                        "59450PUPProgGuild.LampasLauncher_1.11.0.0_x64__bdagfy06snw12",
                    },
                    {
                      PackageFullName:
                        "59450PUPProgGuild.LampasLauncher_1.12.0.0_arm64__bdagfy06snw12",
                      Architectures: [],
                    },
                  ],
                },
              },
              Availabilities: [{ Actions: ["Fulfill"] }],
            },
          ],
        },
      ],
    });
    expect(
      interpretStoreCatalog(missingArchs, "1.10.0", "x64", "10.0.22631"),
    ).toEqual({
      version: "1.11.0",
      source: "store",
    });
    expect(
      interpretStoreCatalog(missingArchs, "1.10.0", "arm64", "10.0.22631"),
    ).toEqual({
      version: "1.12.0",
      source: "store",
    });

    const mixedSkus = storeCatalog({
      Products: [
        {
          ProductId: "9P9WWSV7L7RS",
          DisplaySkuAvailabilities: [
            {
              Sku: {
                Properties: {
                  Packages: [
                    {
                      PackageFullName:
                        "59450PUPProgGuild.LampasLauncher_2.0.0.0_x64__bdagfy06snw12",
                      Architectures: ["x64"],
                    },
                  ],
                },
              },
              Availabilities: [{ Actions: ["Details"] }],
            },
            {
              Sku: {
                Properties: {
                  Packages: [
                    {
                      PackageFullName:
                        "59450PUPProgGuild.LampasLauncher_1.11.0.0_x64__bdagfy06snw12",
                      Architectures: ["x64"],
                    },
                  ],
                },
              },
              Availabilities: [{ Actions: ["Fulfill"] }],
            },
          ],
        },
      ],
    });
    expect(
      interpretStoreCatalog(mixedSkus, "1.10.0", "x64", "10.0.22631"),
    ).toEqual({
      version: "1.11.0",
      source: "store",
    });
  });

  test("returns null when Store version is current or behind", () => {
    expect(
      interpretStoreCatalog(storeCatalog(), "1.11.0", "x64", "10.0.22631"),
    ).toBeNull();
    expect(
      interpretStoreCatalog(storeCatalog(), "1.12.0", "x64", "10.0.22631"),
    ).toBeNull();
  });

  test("LauncherUpdateChecker queries Store Display Catalog when windowsStore is true", async () => {
    const originalFetch = globalThis.fetch;
    const requestedUrls: string[] = [];
    const requestInits: RequestInit[] = [];
    let fail = true;
    globalThis.fetch = (async (
      input: RequestInfo | URL,
      init?: RequestInit,
    ) => {
      const url =
        typeof input === "string"
          ? input
          : input instanceof URL
            ? input.href
            : input.url;
      requestedUrls.push(url);
      requestInits.push(init ?? {});
      if (fail) throw new Error("offline");
      return Response.json(storeCatalog());
    }) as unknown as typeof fetch;

    let now = 1_000_000;
    const checker = new LauncherUpdateChecker(
      () => "1.10.0",
      () => now,
      () => true,
      () => "x64",
      () => "10.0.22631",
    );
    try {
      expect(await checker.check()).toBeNull();
      fail = false;
      const result = await checker.check();
      expect(result).toEqual({
        version: "1.11.0",
        source: "store",
      });
      expect(result?.downloadUrl).toBeUndefined();
      expect(result?.releaseUrl).toBeUndefined();
      expect(requestedUrls.length).toBe(2);
      expect(
        requestedUrls.every((u) =>
          u.startsWith("https://displaycatalog.mp.microsoft.com/v7.0/products"),
        ),
      ).toBe(true);
      const lastHeaders = new Headers(requestInits[1]?.headers);
      expect(lastHeaders.get("Accept")).toBe("application/json");
      expect(requestInits[1]?.credentials).toBe("omit");

      now += 60 * 60 * 1000;
      await checker.check();
      expect(requestedUrls.length).toBe(2);

      now += 6 * 60 * 60 * 1000;
      await checker.check();
      expect(requestedUrls.length).toBe(3);
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  test("Store-mode LauncherUpdateChecker rejects redirects and non-200 responses without caching failures", async () => {
    const originalFetch = globalThis.fetch;
    let mode: "redirect" | "error" | "ok" = "redirect";
    let calls = 0;
    globalThis.fetch = (async () => {
      calls++;
      if (mode === "redirect") {
        return new Response(null, {
          status: 302,
          headers: { location: "https://evil.example/catalog" },
        });
      }
      if (mode === "error") {
        return new Response("upstream error", { status: 503 });
      }
      return Response.json(storeCatalog());
    }) as unknown as typeof fetch;

    const checker = new LauncherUpdateChecker(
      () => "1.10.0",
      () => 1_000_000,
      () => true,
      () => "x64",
      () => "10.0.22631",
    );
    try {
      expect(await checker.check()).toBeNull();
      mode = "error";
      expect(await checker.check()).toBeNull();
      mode = "ok";
      expect(await checker.check()).toEqual({
        version: "1.11.0",
        source: "store",
      });
      expect(calls).toBe(3);
    } finally {
      globalThis.fetch = originalFetch;
    }
  });
});
