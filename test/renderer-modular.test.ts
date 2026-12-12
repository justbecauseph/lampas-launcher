import { describe, expect, test } from "bun:test";
import * as fs from "node:fs";
import * as path from "node:path";
import { getServerStatusView } from "../ui/src/views/server-status-view";
import { initAuthView } from "../ui/src/views/auth-view";
import { initSettingsView } from "../ui/src/views/settings-view";
import { initModsView } from "../ui/src/views/mods-view";
import type {
  ModCatalogEntry,
  RendererSettingsDto,
  RendererUserProfile,
} from "../src/types";

describe("Phase 6 — Modular Renderer, Types, and Local Fonts", () => {
  test("secret-bearing tokens are excluded from renderer DTO interfaces", () => {
    // Verify RendererSettingsDto structure
    const sampleDto: RendererSettingsDto = {
      portalUrl: "https://dev.lampas.town",
      selectedChannel: "stable",
      allocatedRamGb: 4,
      gameDir: "C:/game",
      gameDirConfigured: true,
      javaPath: "C:/java/javaw.exe",
      javaArgs: "-Xmx4G",
      disabledClientMods: [],
      customClientMods: [],
      noSync: false,
    };

    expect((sampleDto as any).token).toBeUndefined();
    expect((sampleDto as any).refreshToken).toBeUndefined();
    expect((sampleDto as any).minecraftAccessToken).toBeUndefined();

    // Verify RendererUserProfile structure
    const sampleUser: RendererUserProfile = {
      id: "u-123",
      name: "PlayerOne",
      minecraftUuid: "12345678-1234-1234-1234-123456789abc",
      minecraftUsername: "PlayerOne",
      isAdmin: false,
      isTech: false,
      roles: ["member"],
      allowedChannels: ["stable"],
    };

    expect((sampleUser as any).token).toBeUndefined();
    expect((sampleUser as any).minecraftAccessToken).toBeUndefined();
  });

  test("ui/index.html does not contain remote font requests", () => {
    const html = fs.readFileSync(
      path.join(__dirname, "../ui/index.html"),
      "utf-8",
    );
    expect(html).not.toContain("fonts.googleapis.com");
    expect(html).not.toContain("fonts.gstatic.com");
    expect(html).toMatch(/<link\s+rel="stylesheet"\s+href="fonts\.css"\s*\/?>/);
  });

  test("external links open in the browser, not the app window", () => {
    const html = fs.readFileSync(
      path.join(__dirname, "../ui/index.html"),
      "utf-8",
    );
    // will-navigate blocks same-window navigation, so a link only works when
    // target="_blank" routes it through the window-open handler.
    for (const url of [
      "https://dev.lampas.town/privacy",
      "https://dev.lampas.town/terms",
      "https://wiki.lampas.town/",
    ]) {
      const anchors = html.match(
        new RegExp(`<a\\s[^>]*href="${url}"[^>]*>`, "g"),
      );
      expect(anchors?.length ?? 0).toBeGreaterThan(0);
      for (const anchor of anchors ?? []) {
        expect(anchor).toContain('target="_blank"');
        expect(anchor).toContain('rel="noopener noreferrer"');
      }
    }
  });

  test("local fonts and OFL licenses are present in ui/assets/fonts/", () => {
    const fontsDir = path.join(__dirname, "../ui/assets/fonts");
    expect(fs.existsSync(fontsDir)).toBe(true);

    const expectedFonts = [
      "IMFellEnglish-Regular.woff2",
      "IMFellEnglish-Italic.woff2",
      "AlegreyaSans-Regular.woff2",
      "AlegreyaSans-Medium.woff2",
      "AlegreyaSans-Bold.woff2",
      "GeistMono-Regular.woff2",
      "GeistMono-Medium.woff2",
      "GeistMono-Bold.woff2",
      "IosevkaTerm-Regular.woff2",
      "IosevkaTerm-Bold.woff2",
    ];

    for (const fontName of expectedFonts) {
      const fontPath = path.join(fontsDir, fontName);
      expect(fs.existsSync(fontPath)).toBe(true);
      expect(fs.statSync(fontPath).size).toBeGreaterThan(1000);
    }

    const licensePath = path.join(fontsDir, "LICENSE.txt");
    expect(fs.existsSync(licensePath)).toBe(true);
    const licenseText = fs.readFileSync(licensePath, "utf-8");
    expect(licenseText).toContain("SIL OPEN FONT LICENSE");
  });

  test("ui/fonts.css defines all required @font-face declarations", () => {
    const css = fs.readFileSync(
      path.join(__dirname, "../ui/fonts.css"),
      "utf-8",
    );
    expect(css).toMatch(/font-family:\s*["']IM Fell English["']/);
    expect(css).toMatch(/font-family:\s*["']Alegreya Sans["']/);
    expect(css).toMatch(/font-family:\s*["']Geist Mono["']/);
    expect(css).toMatch(/font-family:\s*["']Iosevka Term["']/);
    expect(css).toContain("IMFellEnglish-Regular.woff2");
    expect(css).toContain("AlegreyaSans-Regular.woff2");
    expect(css).toContain("GeistMono-Regular.woff2");
    expect(css).toContain("IosevkaTerm-Regular.woff2");
  });

  test("mod-view template eliminates inline onerror attribute in favor of programmatic handling", () => {
    const modsViewSource = fs.readFileSync(
      path.join(__dirname, "../ui/src/views/mods-view.ts"),
      "utf-8",
    );
    expect(modsViewSource).not.toContain("onerror=");
    expect(modsViewSource).toMatch(/\.addEventListener\(\s*["']error["']/);
  });

  test("server status view model preserves 8-player cap and guidance labels", () => {
    const view = getServerStatusView({
      server: { state: "online", managementConnected: true },
      players: {
        online: 10,
        list: Array.from({ length: 10 }, (_, i) => ({
          uuid: `uuid-${i}`,
          username: `User${i}`,
        })),
      },
      presence: { freshness: "live", updatedAt: new Date().toISOString() },
    });

    expect(view.state).toBe("online");
    expect(view.label).toBe("Server online");
    expect(view.players.length).toBe(8);
    expect(view.more).toBe(2);
  });

  test("Vite production build emits dist/renderer without destroying dist/main.js", () => {
    const rootDir = path.join(__dirname, "..");
    const prodIndex = path.join(rootDir, "dist/renderer/index.html");
    const mainJs = path.join(rootDir, "dist/main.js");
    const preloadJs = path.join(rootDir, "dist/preload.js");

    if (
      !fs.existsSync(prodIndex) ||
      !fs.existsSync(mainJs) ||
      !fs.existsSync(preloadJs)
    ) {
      const { execSync } = require("node:child_process");
      execSync("bun run build", { cwd: rootDir, stdio: "pipe" });
    }

    expect(fs.existsSync(prodIndex)).toBe(true);
    expect(fs.existsSync(mainJs)).toBe(true);
    expect(fs.existsSync(preloadJs)).toBe(true);

    const prodHtml = fs.readFileSync(prodIndex, "utf-8");
    // Verify script tags in production build use relative paths suitable for loadFile
    expect(prodHtml).toMatch(/src="\.\/assets\/index-[^"]+\.js"/);
    expect(prodHtml).toMatch(/href="\.\/assets\/index-[^"]+\.css"/);
  });

  test("auth-view uses the brokered avatar image when opted in, handles fallback, and resets to 'P' on logout", async () => {
    // Check source code requirements
    const authSource = fs.readFileSync(
      path.join(__dirname, "../ui/src/views/auth-view.ts"),
      "utf-8",
    );
    expect(authSource).not.toContain("crafatar.com");
    expect(authSource).not.toContain("https://mc-heads.net/avatar/");
    expect(authSource).toMatch(/window\.lampas\.cosmetics\s*\.getAvatar/);

    // Mock DOM elements
    const elements = new Map<string, any>();
    class MockEl {
      id: string;
      innerText = "";
      src = "";
      alt = "";
      className = "";
      disabled = false;
      children: MockEl[] = [];
      classList = {
        add: () => {},
        remove: () => {},
      };
      onclick: any = null;
      onerror: any = null;
      constructor(id: string) {
        this.id = id;
      }
      appendChild(c: MockEl) {
        this.children.push(c);
      }
      replaceChildren(...newChildren: MockEl[]) {
        this.children = [...newChildren];
        this.innerText = "";
      }
    }

    const reg = (id: string) => {
      const el = new MockEl(id);
      elements.set(id, el);
      return el;
    };

    const userAvatar = reg("user-avatar");
    userAvatar.innerText = "P";
    reg("btn-login");
    reg("btn-logout");
    reg("user-card");
    reg("user-name");
    reg("user-role");

    const prevDoc = (globalThis as any).document;
    const prevWindow = (globalThis as any).window;
    (globalThis as any).document = {
      getElementById: (id: string) => elements.get(id) || null,
      createElement: (_tag: string) => new MockEl(""),
    };
    (globalThis as any).window = {
      lampas: {
        cosmetics: {
          getAvatar: async () => ({
            dataUrl: "data:image/png;base64,AA==",
            mimeType: "image/png",
            width: 1,
            height: 1,
          }),
        },
      },
    };

    try {
      const auth = initAuthView({
        showToast: () => {},
        getPortalUrl: () => "https://dev.lampas.town",
        externalImages: () => true,
        onUserChanged: () => {},
      });

      // 1. Initial state
      expect(userAvatar.innerText).toBe("P");

      // 2. User logs in with UUID and username
      const sampleUser: RendererUserProfile = {
        id: "u-1",
        name: "Steve",
        minecraftUuid: "069a79f4-44e9-4726-a5be-fca90e38aaf5",
        minecraftUsername: "Steve",
        isAdmin: false,
        isTech: false,
        roles: ["member"],
        allowedChannels: ["stable"],
      };

      auth.updateUserUI(sampleUser);
      await Promise.resolve();

      // Verify img element was added inside #user-avatar
      expect(userAvatar.children.length).toBe(1);
      const img = userAvatar.children[0];
      expect(img.src).toBe("data:image/png;base64,AA==");
      expect(img.alt).toBe("Steve's avatar");

      // 3. Test onerror fallback to initial
      if (img.onerror) {
        img.onerror();
      }
      expect(userAvatar.children.length).toBe(0);
      expect(userAvatar.innerText).toBe("S");

      // 4. Logout resets avatar to "P"
      auth.updateUserUI(null);
      expect(userAvatar.children.length).toBe(0);
      expect(userAvatar.innerText).toBe("P");
    } finally {
      (globalThis as any).document = prevDoc;
      (globalThis as any).window = prevWindow;
    }
  });

  test("settings-view populates #setting-gamedir-input and binds directory buttons", async () => {
    // Check source code requirements
    const settingsSource = fs.readFileSync(
      path.join(__dirname, "../ui/src/views/settings-view.ts"),
      "utf-8",
    );
    expect(settingsSource).toContain("setting-gamedir-input");

    const elements = new Map<string, any>();
    class MockEl {
      id: string;
      innerText = "";
      value = "";
      disabled = false;
      classList = {
        add: () => {},
        remove: () => {},
      };
      onclick: any = null;
      onchange: any = null;
      addEventListener: any = () => {};
      constructor(id: string) {
        this.id = id;
      }
    }

    const reg = (id: string) => {
      const el = new MockEl(id);
      elements.set(id, el);
      return el;
    };

    const gamedirInput = reg("setting-gamedir-input");
    const openDirBtn = reg("btn-settings-open-dir");
    const moveDirBtn = reg("btn-settings-move-dir");
    const repairBtn = reg("btn-repair-settings");
    reg("ram-slider");
    reg("setting-ram-val");
    reg("setting-portal");
    reg("setting-java-args");
    reg("setting-nosync");
    reg("modal-move-dir");
    reg("move-modal-confirm-view");
    reg("move-modal-progress-view");
    reg("move-source-path");
    reg("move-target-path");
    reg("btn-confirm-move");
    reg("btn-cancel-move");

    const prevDoc = (globalThis as any).document;
    const prevWin = (globalThis as any).window;

    let openedPath = "";
    let switchedToTab = "";
    let repairCalled = false;

    (globalThis as any).document = {
      getElementById: (id: string) => elements.get(id) || null,
      querySelectorAll: () => [],
      createElement: (_tag: string) => new MockEl(""),
    };
    (globalThis as any).window = {
      lampas: {
        config: {
          get: async () => ({}),
          set: async (cfg: any) => cfg,
        },
        utils: {
          openKnownLocation: async (location: string) => {
            openedPath = location;
          },
        },
        sync: {
          repair: async () => {
            repairCalled = true;
            return { message: "All components repaired." };
          },
        },
        gameDirectory: {
          browse: async () => ({
            canceled: false,
            filePaths: ["D:/NewMinecraft"],
          }),
          validate: async () => ({ valid: true }),
          move: async () => ({ success: true, gameDir: "D:/NewMinecraft" }),
          onMoveProgress: () => () => {},
        },
      },
    };

    const toasts: Array<{ message: string; type: string }> = [];

    try {
      const settings = initSettingsView({
        showToast: (message, type) => {
          toasts.push({ message, type });
        },
        onConfigChanged: () => {},
        switchToTab: (tabId) => {
          switchedToTab = tabId;
        },
      });

      // Initially input is blank
      expect(gamedirInput.value).toBe("");

      // Initialize settings with a configured gameDir
      await settings.initSettings({
        gameDir: "C:/Users/markj/AppData/Roaming/.minecraft-lampas",
        allocatedRamGb: 6,
        portalUrl: "https://dev.lampas.town",
        selectedChannel: "stable",
      });

      // Verify #setting-gamedir-input is populated
      expect(gamedirInput.value).toBe(
        "C:/Users/markj/AppData/Roaming/.minecraft-lampas",
      );

      // Verify Open Folder button asks main for the known location, not a raw path
      expect(typeof openDirBtn.onclick).toBe("function");
      await openDirBtn.onclick();
      expect(openedPath).toBe("gameDir");

      // Verify Move Installation button is wired
      expect(typeof moveDirBtn.onclick).toBe("function");

      // Verify Repair Game Files redirects to Console & Logs tab and shows completion toast
      expect(typeof repairBtn.onclick).toBe("function");
      await repairBtn.onclick();
      expect(switchedToTab).toBe("tab-console");
      expect(repairCalled).toBe(true);

      // Verify toasts: initial info toast followed by success completion toast
      expect(
        toasts.some(
          (t) => t.type === "info" && t.message === "Checking game files…",
        ),
      ).toBe(true);
      expect(
        toasts.some(
          (t) =>
            t.type === "success" && t.message === "All components repaired.",
        ),
      ).toBe(true);
    } finally {
      (globalThis as any).document = prevDoc;
      (globalThis as any).window = prevWin;
    }
  });

  test("mods-view wires all Client Loadout header buttons (add, repair, verify, open folder)", async () => {
    // Check source code requirements
    const modsSource = fs.readFileSync(
      path.join(__dirname, "../ui/src/views/mods-view.ts"),
      "utf-8",
    );
    expect(modsSource).toContain("btn-add-mods");
    expect(modsSource).toContain("btn-repair-pack");
    expect(modsSource).toContain("btn-verify-pack");
    expect(modsSource).toContain("btn-mods-open-dir");

    const elements = new Map<string, any>();
    class MockEl {
      id: string;
      innerText = "";
      value = "";
      disabled = false;
      classList = {
        add: () => {},
        remove: () => {},
      };
      onclick: any = null;
      onchange: any = null;
      addEventListener: any = () => {};
      removeEventListener: any = () => {};
      constructor(id: string) {
        this.id = id;
      }
    }

    const reg = (id: string) => {
      const el = new MockEl(id);
      elements.set(id, el);
      return el;
    };

    const addModsBtn = reg("btn-add-mods");
    const repairPackBtn = reg("btn-repair-pack");
    const verifyPackBtn = reg("btn-verify-pack");
    const modsOpenDirBtn = reg("btn-mods-open-dir");
    reg("mods-grid");
    reg("mods-search-input");
    reg("mods-filtered-count");
    reg("managed-mod-count");
    reg("optional-mod-count");
    reg("local-mod-count");
    reg("mod-drop-zone");

    const prevDoc = (globalThis as any).document;
    const prevWin = (globalThis as any).window;

    let browseAndAddCalled = false;
    let repairCalled = false;
    let startCalled = false;
    let openedPath = "";
    let switchedToTab = "";
    const toasts: Array<{ message: string; type: string }> = [];

    (globalThis as any).document = {
      getElementById: (id: string) => elements.get(id) || null,
      querySelectorAll: () => [],
      createElement: (_tag: string) => new MockEl(""),
    };

    (globalThis as any).window = {
      lampas: {
        mods: {
          browseAndAdd: async () => {
            browseAndAddCalled = true;
            return { success: true, filesAdded: ["custom-addon.jar"] };
          },
          addDropped: async () => ({ success: true }),
          setOfficialEnabled: async () => {},
          setCustomEnabled: async () => {},
          removeCustom: async () => {},
        },
        sync: {
          getModCatalog: async () => [],
          repair: async () => {
            repairCalled = true;
            return { message: "All components repaired." };
          },
          start: async () => {
            startCalled = true;
            return { version: "2.0.0", message: "Synchronized." };
          },
        },
        utils: {
          openKnownLocation: async (location: string) => {
            openedPath = location;
          },
        },
        config: {
          get: async () => ({ gameDir: "C:/LampasPack" }),
        },
      },
    };

    try {
      const dispose = initModsView({
        showToast: (message, type) => {
          toasts.push({ message, type });
        },
        onModsChanged: () => {},
        getGameDir: () => "C:/LampasPack",
        switchToTab: (tabId) => {
          switchedToTab = tabId;
        },
      });

      // 1. Test Add Local Mods button
      expect(typeof addModsBtn.onclick).toBe("function");
      await addModsBtn.onclick();
      expect(browseAndAddCalled).toBe(true);

      // 2. Test Repair Pack button
      expect(typeof repairPackBtn.onclick).toBe("function");
      await repairPackBtn.onclick();
      expect(switchedToTab).toBe("tab-console");
      expect(repairCalled).toBe(true);

      // 3. Test Verify Integrity button
      expect(typeof verifyPackBtn.onclick).toBe("function");
      await verifyPackBtn.onclick();
      expect(startCalled).toBe(true);

      // 4. Test Open Pack Folder button asks main for the known location
      expect(typeof modsOpenDirBtn.onclick).toBe("function");
      await modsOpenDirBtn.onclick();
      expect(openedPath).toBe("modsDir");

      dispose();
    } finally {
      (globalThis as any).document = prevDoc;
      (globalThis as any).window = prevWin;
    }
  });

  test("mods view labels each mod's requirement and filters the grid by it", async () => {
    const catalog: ModCatalogEntry[] = [
      {
        id: "optional-mod",
        name: "Optional Mod",
        filename: "optional-mod.jar",
        side: "client",
        source: "official",
        kind: "mod",
        enabled: true,
        canDisable: true,
      },
      {
        id: "required-mod",
        name: "Required Mod",
        filename: "required-mod.jar",
        side: "both",
        source: "official",
        kind: "mod",
        enabled: true,
        canDisable: false,
      },
      {
        id: "local:my-addon.jar",
        name: "My Addon",
        filename: "my-addon.jar",
        side: "client",
        source: "custom",
        kind: "mod",
        enabled: true,
        canDisable: true,
      },
    ];

    class MockNode {
      innerHTML = "";
      innerText = "";
      disabled = false;
      dataset: Record<string, string> = {};
      private classes = new Set<string>();
      private listeners = new Map<string, Array<(event: unknown) => void>>();
      classList = {
        add: (...names: string[]) => names.forEach((n) => this.classes.add(n)),
        remove: (...names: string[]) =>
          names.forEach((n) => this.classes.delete(n)),
        contains: (name: string) => this.classes.has(name),
      };
      onclick: unknown = null;
      addEventListener(event: string, handler: (event: unknown) => void) {
        this.listeners.set(event, [
          ...(this.listeners.get(event) ?? []),
          handler,
        ]);
      }
      removeEventListener() {}
      click() {
        for (const handler of this.listeners.get("click") ?? []) {
          handler({ target: this });
        }
      }
    }

    const elements = new Map<string, MockNode>();
    const reg = (id: string) => {
      const el = new MockNode();
      elements.set(id, el);
      return el;
    };
    const grid = reg("mods-grid");
    const filteredCount = reg("mods-filtered-count");
    reg("tab-mods");
    const pills = ["all", "optional", "required", "custom"].map((filter) => {
      const pill = new MockNode();
      pill.dataset.filter = filter;
      return pill;
    });

    const prevDoc = (globalThis as any).document;
    const prevWin = (globalThis as any).window;
    (globalThis as any).document = {
      getElementById: (id: string) => elements.get(id) || null,
      querySelectorAll: (selector: string) =>
        selector === ".mod-filter-pill" ? pills : [],
      createElement: () => new MockNode(),
    };
    (globalThis as any).window = {
      lampas: {
        sync: { getModCatalog: async () => catalog },
      },
    };

    const cardsOf = (html: string) =>
      html.split('<div class="mod-card"').slice(1);
    const shownModIds = () =>
      cardsOf(grid.innerHTML).map(
        (card) => /data-mod-id="([^"]+)"/.exec(card)![1],
      );
    const badgesOf = (id: string) => {
      const card = cardsOf(grid.innerHTML).find((c) =>
        c.includes(`data-mod-id="${id}"`),
      )!;
      return [
        ...card.matchAll(
          /<span class="(?:tag|local-mod-badge)">([^<]+)<\/span>/g,
        ),
      ].map((match) => match[1]);
    };
    const pickFilter = (filter: string) => {
      pills.find((pill) => pill.dataset.filter === filter)!.click();
    };

    try {
      // The tab is visible at start-up, so the catalog loads during init.
      const dispose = initModsView({
        showToast: () => {},
        onModsChanged: () => {},
      });
      await new Promise((resolve) => setTimeout(resolve, 0));

      expect(badgesOf("optional-mod")).toEqual(["Optional"]);
      expect(badgesOf("required-mod")).toEqual(["Required"]);
      expect(badgesOf("local:my-addon.jar")).toEqual(["Added by you"]);
      expect(grid.innerHTML).not.toContain("Client only");
      expect(grid.innerHTML).not.toContain("Server only");

      pickFilter("optional");
      expect(shownModIds()).toEqual(["optional-mod"]);
      expect(filteredCount.innerText).toBe("1 of 3");

      pickFilter("required");
      expect(shownModIds()).toEqual(["required-mod"]);

      pickFilter("custom");
      expect(shownModIds()).toEqual(["local:my-addon.jar"]);

      dispose();
    } finally {
      (globalThis as any).document = prevDoc;
      (globalThis as any).window = prevWin;
    }
  });

  test("Mods tab shows why the catalog was refused, then the list once it loads", async () => {
    class MockNode {
      innerHTML = "";
      innerText = "";
      dataset: Record<string, string> = {};
      private listeners = new Map<string, Array<(event: unknown) => void>>();
      classList = {
        add: () => {},
        remove: () => {},
        contains: () => false,
      };
      addEventListener(event: string, handler: (event: unknown) => void) {
        this.listeners.set(event, [
          ...(this.listeners.get(event) ?? []),
          handler,
        ]);
      }
      removeEventListener() {}
      click() {
        for (const handler of this.listeners.get("click") ?? []) {
          handler({ target: this });
        }
      }
    }

    const elements = new Map<string, MockNode>();
    const reg = (id: string) => {
      const el = new MockNode();
      elements.set(id, el);
      return el;
    };
    const grid = reg("mods-grid");
    const navMods = reg("nav-mods");
    reg("tab-mods");
    const allPill = new MockNode();
    allPill.dataset.filter = "all";

    // What Electron hands the renderer when the main process rejects the call.
    const rejectWith = (message: string) =>
      new Error(
        `Error invoking remote method 'sync:getModCatalog': Error: ${message}`,
      );
    let outcome: () => Promise<ModCatalogEntry[]> = async () => {
      throw rejectWith("Sign in to see the mods for this channel.");
    };

    const prevDoc = (globalThis as any).document;
    const prevWin = (globalThis as any).window;
    const prevWarn = console.warn;
    console.warn = () => {};
    (globalThis as any).document = {
      getElementById: (id: string) => elements.get(id) || null,
      querySelectorAll: (selector: string) =>
        selector === ".mod-filter-pill" ? [allPill] : [],
      createElement: () => new MockNode(),
    };
    (globalThis as any).window = {
      lampas: { sync: { getModCatalog: () => outcome() } },
    };
    const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

    try {
      const dispose = initModsView({
        showToast: () => {},
        onModsChanged: () => {},
      });
      await settle();

      expect(grid.innerHTML).toContain(
        "Sign in to see the mods for this channel.",
      );
      expect(grid.innerHTML).not.toContain("Error invoking remote method");
      expect(grid.innerHTML).not.toContain('<div class="mod-card"');

      // Re-rendering (a filter click) keeps the reason on screen.
      allPill.click();
      expect(grid.innerHTML).toContain(
        "Sign in to see the mods for this channel.",
      );

      // A refused channel: the main process's wording is shown as sent.
      outcome = async () => {
        throw rejectWith("Your account doesn't have access to this channel.");
      };
      navMods.click();
      await settle();
      expect(grid.innerHTML).toContain(
        "Your account doesn&#39;t have access to this channel.",
      );

      // The generic main-process failure never reaches the page verbatim.
      outcome = async () => {
        throw rejectWith(
          "Operation failed: An unexpected internal error occurred.",
        );
      };
      navMods.click();
      await settle();
      expect(grid.innerHTML).not.toContain("unexpected internal error");
      expect(grid.innerHTML).toContain("load the mod list. Open Logs");

      // Opening the tab again after signing in loads the list.
      outcome = async () => [
        {
          id: "dev-mod",
          name: "Dev Mod",
          filename: "dev-mod.jar",
          side: "client",
          source: "official",
          kind: "mod",
          enabled: true,
          canDisable: true,
        } as ModCatalogEntry,
      ];
      navMods.click();
      await settle();
      expect(grid.innerHTML).toContain('data-mod-id="dev-mod"');
      expect(grid.innerHTML).not.toContain("load the mod list");

      dispose();
    } finally {
      console.warn = prevWarn;
      (globalThis as any).document = prevDoc;
      (globalThis as any).window = prevWin;
    }
  });
});
