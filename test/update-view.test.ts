import { describe, expect, test } from "bun:test";
import { initUpdateView } from "../ui/src/views/update-view";
import type { LauncherUpdateInfo } from "../src/types";

class MockElement {
  innerText = "";
  disabled = false;
  title = "";
  attributes = new Map<string, string>();
  classList = {
    classes: new Set<string>(["hidden"]),
    add: (...c: string[]) =>
      c.forEach((cls) => this.classList.classes.add(cls)),
    remove: (...c: string[]) =>
      c.forEach((cls) => this.classList.classes.delete(cls)),
    contains: (cls: string) => this.classList.classes.has(cls),
  };
  onclick: (() => void) | null = null;
  removeAttribute(name: string): void {
    this.attributes.delete(name);
    if (name === "title") this.title = "";
  }
}

function setupDom(
  checkImpl: () => Promise<LauncherUpdateInfo | null>,
  openStoreImpl: () => Promise<string>,
  openSourcePageImpl: (url: string) => Promise<string>,
) {
  const prevDoc = (globalThis as any).document;
  const prevWin = (globalThis as any).window;

  const card = new MockElement();
  const notesBtn = new MockElement();
  const downloadBtn = new MockElement();
  const elements = new Map<string, MockElement>([
    ["update-card", card],
    ["btn-update-notes", notesBtn],
    ["btn-update-download", downloadBtn],
  ]);

  (globalThis as any).document = {
    hidden: false,
    getElementById: (id: string) => elements.get(id) ?? null,
  };
  (globalThis as any).window = {
    lampas: {
      updates: {
        check: checkImpl,
        openStore: openStoreImpl,
      },
      utils: {
        openSourcePage: openSourcePageImpl,
      },
    },
  };

  return {
    card,
    notesBtn,
    downloadBtn,
    restore: () => {
      (globalThis as any).document = prevDoc;
      (globalThis as any).window = prevWin;
    },
  };
}

describe("update-view", () => {
  test("renders Store update with non-clickable version and Open Store action", async () => {
    let openStoreCalls = 0;
    const openedUrls: string[] = [];
    const dom = setupDom(
      async () => ({ version: "1.11.0", source: "store" }),
      async () => {
        openStoreCalls++;
        throw new Error("Store protocol unavailable");
      },
      async (url: string) => {
        openedUrls.push(url);
        return url;
      },
    );

    let dispose: (() => void) | undefined;
    try {
      dispose = initUpdateView();
      await new Promise((r) => setTimeout(r, 0));

      expect(dom.card.classList.contains("hidden")).toBe(false);
      expect(dom.notesBtn.innerText).toBe("Version 1.11.0");
      expect(dom.notesBtn.disabled).toBe(true);
      expect(dom.downloadBtn.innerText).toBe("Open Store");

      dom.downloadBtn.onclick?.();
      dom.notesBtn.onclick?.();
      await new Promise((r) => setTimeout(r, 0));

      expect(openStoreCalls).toBe(1);
      expect(openedUrls).toEqual([]);
    } finally {
      dispose?.();
      dom.restore();
    }
  });

  test("renders GitHub update with release notes link and Download action", async () => {
    let openStoreCalls = 0;
    const openedUrls: string[] = [];
    const dom = setupDom(
      async () => ({
        version: "1.11.0",
        releaseUrl:
          "https://github.com/justbecauseph/lampas-launcher/releases/tag/v1.11.0",
        downloadUrl:
          "https://github.com/justbecauseph/lampas-launcher/releases/download/v1.11.0/LampasLauncher-Setup-1.11.0.exe",
        source: "github",
      }),
      async () => {
        openStoreCalls++;
        return "";
      },
      async (url: string) => {
        openedUrls.push(url);
        return url;
      },
    );

    let dispose: (() => void) | undefined;
    try {
      dispose = initUpdateView();
      await new Promise((r) => setTimeout(r, 0));

      expect(dom.card.classList.contains("hidden")).toBe(false);
      expect(dom.notesBtn.innerText).toBe("Version 1.11.0 · What's new");
      expect(dom.notesBtn.disabled).toBe(false);
      expect(dom.notesBtn.title).toBe("See what's new on GitHub");
      expect(dom.downloadBtn.innerText).toBe("Download");

      dom.downloadBtn.onclick?.();
      dom.notesBtn.onclick?.();
      await new Promise((r) => setTimeout(r, 0));

      expect(openStoreCalls).toBe(0);
      expect(openedUrls).toEqual([
        "https://github.com/justbecauseph/lampas-launcher/releases/download/v1.11.0/LampasLauncher-Setup-1.11.0.exe",
        "https://github.com/justbecauseph/lampas-launcher/releases/tag/v1.11.0",
      ]);
    } finally {
      dispose?.();
      dom.restore();
    }
  });
});
