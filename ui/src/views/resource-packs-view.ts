import type { ResourcePackEntry, ResourcePackListing } from "../types";
import { formatFriendlyError, isUserCancelled } from "../utils";

export interface ResourcePacksViewOptions {
  showToast: (
    message: string,
    type: "info" | "success" | "error",
    duration?: number,
  ) => void;
}

function formatBytes(bytes?: number): string {
  if (!bytes || isNaN(bytes)) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function escapeHtml(value?: string | number): string {
  return String(value ?? "").replace(
    /[&<>'"]/g,
    (char) =>
      ({
        "&": "&amp;",
        "<": "&lt;",
        ">": "&gt;",
        "'": "&#39;",
        '"': "&quot;",
      })[char] || char,
  );
}

/** "Faithful-32x.zip" → "Faithful-32x". */
export function resourcePackDisplayName(filename: string): string {
  return filename.replace(/\.zip$/i, "");
}

export function renderResourcePackCard(pack: ResourcePackEntry): string {
  const name = escapeHtml(resourcePackDisplayName(pack.filename));
  const filename = escapeHtml(pack.filename);
  const size = formatBytes(pack.size);
  const initial = escapeHtml(
    (resourcePackDisplayName(pack.filename)[0] || "R").toUpperCase(),
  );

  if (pack.source === "pack") {
    const description = pack.installed
      ? "The server needs this pack, so the launcher keeps it on."
      : "The server needs this pack. It downloads when you press Play.";
    return `
      <div class="mod-card" data-resourcepack="${filename}">
        <div class="flex items-start gap-3">
          <div class="mod-icon-wrapper"><div class="mod-icon-fallback">${initial}</div></div>
          <div class="min-w-0 flex-1">
            <div class="flex items-center justify-between gap-1">
              <h5 class="mod-name truncate" title="${name}">${name}</h5>
              <div class="flex items-center gap-1"><span class="tag">Required</span></div>
            </div>
            <p class="mod-description line-clamp-2">${description}</p>
          </div>
        </div>
        <div class="mod-meta">
          <div class="flex items-center gap-1 overflow-hidden">
            <span class="mod-category">#server</span>
          </div>
          <div class="flex items-center gap-2 flex-shrink-0">
            <span>${size}</span>
          </div>
        </div>
      </div>
    `;
  }

  const versionNote =
    pack.compatibility === "old"
      ? " Made for an older Minecraft version, so parts may look wrong."
      : pack.compatibility === "new"
        ? " Made for a newer Minecraft version, so parts may look wrong."
        : "";
  const description = pack.installed
    ? (pack.enabled
        ? "On. Stays when the pack updates."
        : "Off. Turn it on to use it in-game.") + versionNote
    : "The file is missing from the resource packs folder. Remove it and add it again.";
  return `
    <div class="mod-card" data-resourcepack="${filename}">
      <div class="flex items-start gap-3">
        <div class="mod-icon-wrapper"><div class="mod-icon-fallback">${initial}</div></div>
        <div class="min-w-0 flex-1">
          <div class="flex items-center justify-between gap-1">
            <h5 class="mod-name truncate" title="${name}">${name}</h5>
            <div class="flex items-center gap-1">
              <span class="local-mod-badge">Added by you</span>
              <label class="mod-switch" title="${pack.enabled ? "Turn off" : "Turn on"} ${name}">
                <input class="js-resourcepack-toggle" type="checkbox" data-filename="${filename}" ${pack.enabled ? "checked" : ""} ${pack.installed ? "" : "disabled"}>
                <span></span>
              </label>
            </div>
          </div>
          <p class="mod-description line-clamp-2">${escapeHtml(description)}</p>
        </div>
      </div>
      <div class="mod-meta">
        <div class="flex items-center gap-1 overflow-hidden">
          <span class="mod-category">#custom</span>
        </div>
        <div class="flex items-center gap-2 flex-shrink-0">
          <span>${size}</span>
          <button class="mod-remove-btn js-resourcepack-remove" data-filename="${filename}" title="Remove this resource pack">Remove</button>
        </div>
      </div>
    </div>
  `;
}

export function renderResourcePackList(listing: ResourcePackListing): string {
  const custom = listing.packs.filter((p) => p.source === "custom");
  const server = listing.packs.filter((p) => p.source === "pack");

  const customHtml =
    custom.length > 0
      ? `<div class="grid grid-cols-2 gap-3">${custom.map(renderResourcePackCard).join("")}</div>`
      : `<div class="empty-state">No resource packs of your own yet. Drop a .zip above to add one.</div>`;
  const serverHtml =
    server.length > 0
      ? `<div class="grid grid-cols-2 gap-3">${server.map(renderResourcePackCard).join("")}</div>`
      : `<div class="empty-state">The server's packs appear here after you press Play once.</div>`;

  return `
    <div class="space-y-3">
      <h4 class="eyebrow flex items-center gap-2">
        <span>Your packs</span>
        <span class="badge">${custom.length}</span>
      </h4>
      ${customHtml}
    </div>
    <div class="space-y-3">
      <h4 class="eyebrow flex items-center gap-2">
        <span>Server packs</span>
        <span class="badge">${server.length}</span>
      </h4>
      ${serverHtml}
    </div>
  `;
}

export function initResourcePacksView(
  options: ResourcePacksViewOptions,
): () => void {
  const { showToast } = options;

  const list = document.getElementById(
    "resourcepacks-list",
  ) as HTMLElement | null;
  const notice = document.getElementById(
    "resourcepacks-notice",
  ) as HTMLElement | null;
  const btnAdd = document.getElementById(
    "btn-add-resourcepacks",
  ) as HTMLButtonElement | null;
  const btnOpenDir = document.getElementById(
    "btn-resourcepacks-open-dir",
  ) as HTMLButtonElement | null;
  const dropZone = document.getElementById(
    "resourcepack-drop-zone",
  ) as HTMLElement | null;

  let listing: ResourcePackListing = {
    packs: [],
    optionsReadable: true,
    gameOptionsExist: true,
  };
  let isMutating = false;

  function render(): void {
    if (!list) return;
    list.innerHTML = renderResourcePackList(listing);
    if (notice) {
      const text = !listing.gameOptionsExist
        ? "Press Play once so Minecraft creates its game options. Until then, packs you add stay off."
        : !listing.optionsReadable
          ? "The launcher can't read the resource pack list in your game options, so on and off may be wrong here. Turn packs on in Minecraft under Options → Resource Packs."
          : "";
      notice.innerText = text;
      notice.classList.toggle("hidden", text === "");
    }
  }

  function apply(result: unknown): void {
    if (result && Array.isArray((result as ResourcePackListing).packs)) {
      listing = result as ResourcePackListing;
      render();
    }
  }

  async function load(): Promise<void> {
    if (!window.lampas.resourcePacks?.list) return;
    try {
      apply(await window.lampas.resourcePacks.list());
    } catch (err: any) {
      if (list) {
        list.innerHTML = `<div class="empty-state">${escapeHtml(
          formatFriendlyError(err, "Couldn't load your resource packs."),
        )}</div>`;
      }
    }
  }

  function importErrorToast(err: unknown): void {
    if (isUserCancelled(err)) return;
    showToast(
      `Couldn't add the resource pack: ${formatFriendlyError(err)}`,
      "error",
      6000,
    );
  }

  async function importPacks(
    run: () => Promise<ResourcePackListing>,
    fromDialog: boolean,
  ): Promise<void> {
    if (isMutating) return;
    const before = JSON.stringify(listing.packs);
    isMutating = true;
    try {
      const result = await run();
      apply(result);
      // A cancelled dialog returns the unchanged list.
      if (!fromDialog || JSON.stringify(listing.packs) !== before) {
        if (result?.message) {
          showToast(
            `Resource packs added, but not turned on: ${result.message}`,
            "info",
            6000,
          );
        } else {
          showToast("Resource packs added.", "success");
        }
      }
    } catch (err) {
      importErrorToast(err);
    } finally {
      isMutating = false;
    }
  }

  const browseAndAdd = () =>
    importPacks(() => window.lampas.resourcePacks.browseAndAdd(), true);

  if (btnAdd) btnAdd.onclick = () => void browseAndAdd();

  if (btnOpenDir) {
    btnOpenDir.onclick = async () => {
      // Main only opens known location identifiers, never raw paths.
      await window.lampas.utils.openKnownLocation("resourcePacksDir");
    };
  }

  if (dropZone) {
    dropZone.onclick = (e) => {
      if ((e.target as HTMLElement)?.closest?.(".badge")) return;
      void browseAndAdd();
    };
    dropZone.addEventListener("dragover", (e) => {
      e.preventDefault();
      dropZone.classList.add("drag-active");
    });
    dropZone.addEventListener("dragleave", () => {
      dropZone.classList.remove("drag-active");
    });
    dropZone.addEventListener("drop", async (e) => {
      e.preventDefault();
      dropZone.classList.remove("drag-active");
      const dropped = Array.from(e.dataTransfer?.files || []);
      const files = dropped.filter((f) =>
        f.name.toLowerCase().endsWith(".zip"),
      );
      if (files.length === 0) {
        if (dropped.length > 0) {
          showToast("Resource packs must be .zip files.", "error");
        }
        return;
      }
      await importPacks(
        () => window.lampas.resourcePacks.addDropped(files),
        false,
      );
    });
  }

  if (list) {
    list.addEventListener("click", async (e) => {
      const removeBtn = (e.target as HTMLElement).closest<HTMLButtonElement>(
        ".js-resourcepack-remove",
      );
      if (!removeBtn?.dataset.filename || isMutating) return;
      const filename = removeBtn.dataset.filename;
      const name = resourcePackDisplayName(filename);
      isMutating = true;
      removeBtn.disabled = true;
      try {
        apply(await window.lampas.resourcePacks.remove(filename));
        showToast(`Removed ${name}.`, "info");
      } catch (err) {
        removeBtn.disabled = false;
        showToast(
          `Couldn't remove ${name}: ${formatFriendlyError(err)}`,
          "error",
        );
      } finally {
        isMutating = false;
      }
    });

    list.addEventListener("change", async (e) => {
      const target = e.target as HTMLInputElement;
      if (!target.classList.contains("js-resourcepack-toggle")) return;
      if (isMutating) {
        target.checked = !target.checked;
        return;
      }
      const filename = target.dataset.filename || "";
      const name = resourcePackDisplayName(filename);
      const enabled = target.checked;
      isMutating = true;
      target.disabled = true;
      try {
        apply(await window.lampas.resourcePacks.setEnabled(filename, enabled));
        showToast(`Turned ${enabled ? "on" : "off"} ${name}.`, "info", 1500);
      } catch (err) {
        target.checked = !enabled;
        target.disabled = false;
        showToast(
          `Couldn't turn ${enabled ? "on" : "off"} ${name}: ${formatFriendlyError(err)}`,
          "error",
        );
      } finally {
        isMutating = false;
      }
    });
  }

  // Reload whenever the tab is opened: a sync or the game may have changed
  // options.txt or downloaded the server's packs since.
  const navResources = document.getElementById("nav-resources");
  const onOpen = () => void load();
  navResources?.addEventListener("click", onOpen);
  const onGameFilesRemoved = () => {
    const tab = document.getElementById("tab-resources");
    if (tab && !tab.classList.contains("hidden")) void load();
  };
  window.addEventListener?.("lampas:game-files-removed", onGameFilesRemoved);

  return () => {
    navResources?.removeEventListener("click", onOpen);
    window.removeEventListener?.(
      "lampas:game-files-removed",
      onGameFilesRemoved,
    );
  };
}
