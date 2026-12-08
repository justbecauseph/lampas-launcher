import { describe, expect, test } from "bun:test";
import * as fs from "node:fs";
import * as path from "node:path";
import {
  renderResourcePackCard,
  renderResourcePackList,
} from "../ui/src/views/resource-packs-view";

describe("Resource packs tab rendering", () => {
  test("a server pack is marked Required and has no toggle or remove button", () => {
    const html = renderResourcePackCard({
      filename: "Lampas.zip",
      id: "lampas-resources",
      source: "pack",
      enabled: true,
      installed: true,
      size: 2048,
    });
    expect(html).toContain("Required");
    expect(html).toContain(">Lampas<");
    expect(html).not.toContain("js-resourcepack-toggle");
    expect(html).not.toContain("js-resourcepack-remove");
  });

  test("a server pack not downloaded yet says it arrives with Play", () => {
    const html = renderResourcePackCard({
      filename: "Lampas.zip",
      source: "pack",
      enabled: false,
      installed: false,
    });
    expect(html).toContain("downloads when you press Play");
  });

  test("a player pack has a toggle that reflects options.txt, and Remove", () => {
    const on = renderResourcePackCard({
      filename: "Faithful.zip",
      source: "custom",
      enabled: true,
      installed: true,
      size: 10,
    });
    expect(on).toMatch(/class="js-resourcepack-toggle"[^>]*checked/);
    expect(on).toContain('data-filename="Faithful.zip"');
    expect(on).toContain("js-resourcepack-remove");

    const missing = renderResourcePackCard({
      filename: "Faithful.zip",
      source: "custom",
      enabled: false,
      installed: false,
    });
    expect(missing).toMatch(/class="js-resourcepack-toggle"[^>]*disabled/);
    expect(missing).toContain("missing from the resource packs folder");
  });

  test("escapes pack filenames", () => {
    const html = renderResourcePackCard({
      filename: '<img src=x onerror="alert(1)">.zip',
      source: "custom",
      enabled: false,
      installed: true,
    });
    expect(html).not.toContain("<img");
    expect(html).toContain("&lt;img");
  });

  test("shows both groups with their empty states", () => {
    const html = renderResourcePackList({
      packs: [],
      optionsReadable: true,
      gameOptionsExist: true,
    });
    expect(html).toContain("Your packs");
    expect(html).toContain("Server packs");
    expect(html).toContain("No resource packs of your own yet");
    expect(html).toContain("after you press Play once");
  });

  test("the sidebar links the Resource packs tab", () => {
    const html = fs.readFileSync(
      path.join(__dirname, "../ui/index.html"),
      "utf-8",
    );
    expect(html).toContain('id="nav-resources"');
    expect(html).toContain('id="tab-resources"');
    expect(html).toContain('id="resourcepacks-list"');
  });
});
