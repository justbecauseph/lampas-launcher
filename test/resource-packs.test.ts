import { describe, expect, mock, test } from "bun:test";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

mock.module("electron", () => ({
  app: {
    getPath: () => os.tmpdir(),
    getName: () => "Lampas Launcher",
    getVersion: () => "1.4.0",
  },
  shell: { openPath: async () => "", openExternal: async () => undefined },
}));

const {
  GameOptionsMissingError,
  assertResourcePackArchive,
  declaredPackFormats,
  gameResourcePackFormat,
  isResourcePackSelected,
  listZipEntryNames,
  readSelectedResourcePacks,
  readZipEntry,
  resourcePackCompatibility,
  reconcileRequiredResourcePacks,
  reconcileResourcePacks,
  setResourcePackSelected,
  verifyRequiredResourcePacks,
} = await import("../src/resource-packs");
import { zipSync } from "fflate";
import type { RequiredResourcePack } from "../src/types";

describe("reconcileResourcePacks helper", () => {
  test("adds required pack to default vanilla list", () => {
    const existing = ["vanilla"];
    const current = ["file/Lampas-Resources-2.0.0.zip"];
    const old: string[] = [];
    expect(reconcileResourcePacks(existing, current, old)).toEqual([
      "vanilla",
      "file/Lampas-Resources-2.0.0.zip",
    ]);
  });

  test("preserves existing unrelated user packs and their ordering", () => {
    const existing = ["vanilla", "file/Faithful32.zip", "file/CustomAudio.zip"];
    const current = ["file/Lampas-Resources-2.0.0.zip"];
    const old: string[] = [];
    expect(reconcileResourcePacks(existing, current, old)).toEqual([
      "vanilla",
      "file/Faithful32.zip",
      "file/CustomAudio.zip",
      "file/Lampas-Resources-2.0.0.zip",
    ]);
  });

  test("replaces old managed version with new version and preserves user packs", () => {
    const existing = [
      "vanilla",
      "file/Faithful32.zip",
      "file/Lampas-Resources-2.0.0.zip",
      "file/CustomAudio.zip",
    ];
    const current = ["file/Lampas-Resources-2.1.0.zip"];
    const old = ["file/Lampas-Resources-2.0.0.zip"];
    expect(reconcileResourcePacks(existing, current, old)).toEqual([
      "vanilla",
      "file/Faithful32.zip",
      "file/CustomAudio.zip",
      "file/Lampas-Resources-2.1.0.zip",
    ]);
  });

  test("removes obsolete managed packs when required set becomes empty", () => {
    const existing = [
      "vanilla",
      "file/Faithful32.zip",
      "file/Lampas-Resources-2.0.0.zip",
    ];
    const current: string[] = [];
    const old = ["file/Lampas-Resources-2.0.0.zip"];
    expect(reconcileResourcePacks(existing, current, old)).toEqual([
      "vanilla",
      "file/Faithful32.zip",
    ]);
  });

  test("preserves deterministic ordering among multiple required packs", () => {
    const existing = ["vanilla", "file/UserPack.zip"];
    const current = ["file/PackA.zip", "file/PackB.zip", "file/PackC.zip"];
    const old: string[] = [];
    expect(reconcileResourcePacks(existing, current, old)).toEqual([
      "vanilla",
      "file/UserPack.zip",
      "file/PackA.zip",
      "file/PackB.zip",
      "file/PackC.zip",
    ]);
  });

  test("deduplicates multiple identical required entries", () => {
    const existing = ["vanilla"];
    const current = ["file/PackA.zip", "file/PackA.zip", "file/PackB.zip"];
    const old: string[] = [];
    expect(reconcileResourcePacks(existing, current, old)).toEqual([
      "vanilla",
      "file/PackA.zip",
      "file/PackB.zip",
    ]);
  });
});

describe("verifyRequiredResourcePacks SHA-256 verification", () => {
  function createTestEnvironment() {
    const dir = fs.mkdtempSync(
      path.join(os.tmpdir(), "lampas-rp-verify-test-"),
    );
    const rpDir = path.join(dir, "resourcepacks");
    fs.mkdirSync(rpDir, { recursive: true });

    return {
      dir,
      rpDir,
      createPackFile: (filename: string, content = "dummy zip content") => {
        const filePath = path.join(rpDir, filename);
        fs.writeFileSync(filePath, content);
        const hash = crypto.createHash("sha256").update(content).digest("hex");
        return { filePath, hash, size: Buffer.byteLength(content) };
      },
    };
  }

  test("passes when file exists and hash matches", async () => {
    const env = createTestEnvironment();
    try {
      const { hash } = env.createPackFile(
        "test-pack.zip",
        "valid pack content",
      );
      const required: RequiredResourcePack[] = [
        {
          id: "test-pack",
          filename: "test-pack.zip",
          path: "resourcepacks/test-pack.zip",
          sha256: hash,
        },
      ];
      await expect(
        verifyRequiredResourcePacks(env.dir, required),
      ).resolves.toBeUndefined();
    } finally {
      fs.rmSync(env.dir, { recursive: true, force: true });
    }
  });

  test("fails when file exists but hash mismatches", async () => {
    const env = createTestEnvironment();
    try {
      env.createPackFile("test-pack.zip", "actual pack content");
      const required: RequiredResourcePack[] = [
        {
          id: "test-pack",
          filename: "test-pack.zip",
          path: "resourcepacks/test-pack.zip",
          sha256: "0".repeat(64),
        },
      ];
      await expect(
        verifyRequiredResourcePacks(env.dir, required),
      ).rejects.toThrow(
        /Required resource pack 'test-pack' failed integrity verification/,
      );
    } finally {
      fs.rmSync(env.dir, { recursive: true, force: true });
    }
  });

  test("fails when file is missing", async () => {
    const env = createTestEnvironment();
    try {
      const required: RequiredResourcePack[] = [
        {
          id: "missing-pack",
          filename: "missing-pack.zip",
          path: "resourcepacks/missing-pack.zip",
          sha256: "a".repeat(64),
        },
      ];
      await expect(
        verifyRequiredResourcePacks(env.dir, required),
      ).rejects.toThrow(/File missing at resourcepacks\/missing-pack\.zip/);
    } finally {
      fs.rmSync(env.dir, { recursive: true, force: true });
    }
  });
});

describe("reconcileRequiredResourcePacks integration", () => {
  function createTestEnvironment() {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "lampas-rp-test-"));
    const rpDir = path.join(dir, "resourcepacks");
    const stateDir = path.join(dir, ".lampas");
    fs.mkdirSync(rpDir, { recursive: true });
    fs.mkdirSync(stateDir, { recursive: true });

    return {
      dir,
      rpDir,
      stateDir,
      optionsPath: path.join(dir, "options.txt"),
      createPackFile: (filename: string, content = "dummy zip content") => {
        const filePath = path.join(rpDir, filename);
        fs.writeFileSync(filePath, content);
        const hash = crypto.createHash("sha256").update(content).digest("hex");
        return { filePath, hash, size: Buffer.byteLength(content) };
      },
    };
  }

  test("creates options.txt when it does not exist", async () => {
    const env = createTestEnvironment();
    try {
      const { hash } = env.createPackFile("Lampas-Resources-2.0.0.zip");
      const required: RequiredResourcePack[] = [
        {
          id: "lampas",
          filename: "Lampas-Resources-2.0.0.zip",
          path: "resourcepacks/Lampas-Resources-2.0.0.zip",
          sha256: hash,
        },
      ];

      const result = await reconcileRequiredResourcePacks(env.dir, {
        required,
        previousManaged: [],
      });

      expect(result).toEqual(["Lampas-Resources-2.0.0.zip"]);
      expect(fs.existsSync(env.optionsPath)).toBe(true);
      const content = fs.readFileSync(env.optionsPath, "utf-8");
      expect(content).toContain(
        'resourcePacks:["vanilla","file/Lampas-Resources-2.0.0.zip"]',
      );
    } finally {
      fs.rmSync(env.dir, { recursive: true, force: true });
    }
  });

  test("cleans options.txt when required set becomes empty", async () => {
    const env = createTestEnvironment();
    try {
      const initialOptions = [
        "gamma:1.0",
        'resourcePacks:["vanilla","file/UserTexture.zip","file/Lampas-Resources-2.0.0.zip"]',
      ].join("\n");
      fs.writeFileSync(env.optionsPath, initialOptions, "utf-8");

      const result = await reconcileRequiredResourcePacks(env.dir, {
        required: [],
        previousManaged: ["Lampas-Resources-2.0.0.zip"],
      });

      expect(result).toEqual([]);
      const content = fs.readFileSync(env.optionsPath, "utf-8");
      expect(content).not.toContain("Lampas-Resources-2.0.0.zip");
      expect(content).toContain(
        'resourcePacks:["vanilla","file/UserTexture.zip"]',
      );
      expect(content).toContain("gamma:1.0");
    } finally {
      fs.rmSync(env.dir, { recursive: true, force: true });
    }
  });

  test("preserves CRLF line endings in options.txt", async () => {
    const env = createTestEnvironment();
    try {
      const { hash } = env.createPackFile("Lampas-Resources-2.1.0.zip");
      const initialOptions =
        'gamma:1.0\r\nresourcePacks:["vanilla"]\r\nfov:70.0\r\n';
      fs.writeFileSync(env.optionsPath, initialOptions, "utf-8");

      const required: RequiredResourcePack[] = [
        {
          id: "lampas",
          filename: "Lampas-Resources-2.1.0.zip",
          path: "resourcepacks/Lampas-Resources-2.1.0.zip",
          sha256: hash,
        },
      ];

      await reconcileRequiredResourcePacks(env.dir, {
        required,
        previousManaged: [],
      });

      const content = fs.readFileSync(env.optionsPath, "utf-8");
      expect(content.includes("\r\n")).toBe(true);
      expect(content).toContain(
        'resourcePacks:["vanilla","file/Lampas-Resources-2.1.0.zip"]',
      );
      expect(content).toContain("fov:70.0");
    } finally {
      fs.rmSync(env.dir, { recursive: true, force: true });
    }
  });

  test("reconstructs malformed options.txt line and creates backup", async () => {
    const env = createTestEnvironment();
    try {
      const { hash } = env.createPackFile("Lampas-Resources-2.0.0.zip");
      const malformedOptions =
        "gamma:1.0\nresourcePacks:[MALFORMED_JSON{{\nfov:70.0\n";
      fs.writeFileSync(env.optionsPath, malformedOptions, "utf-8");

      const required: RequiredResourcePack[] = [
        {
          id: "lampas",
          filename: "Lampas-Resources-2.0.0.zip",
          path: "resourcepacks/Lampas-Resources-2.0.0.zip",
          sha256: hash,
        },
      ];

      await reconcileRequiredResourcePacks(env.dir, {
        required,
        previousManaged: [],
      });

      const backupPath = path.join(env.dir, "options.txt.lampas-backup");
      expect(fs.existsSync(backupPath)).toBe(true);
      expect(fs.readFileSync(backupPath, "utf-8")).toBe(malformedOptions);

      const content = fs.readFileSync(env.optionsPath, "utf-8");
      expect(content).toContain(
        'resourcePacks:["vanilla","file/Lampas-Resources-2.0.0.zip"]',
      );
      expect(content).toContain("gamma:1.0");
      expect(content).toContain("fov:70.0");
    } finally {
      fs.rmSync(env.dir, { recursive: true, force: true });
    }
  });
});

describe("player resource pack selection in options.txt", () => {
  function gameDir(options?: string): string {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "lampas-rp-select-"));
    if (options !== undefined) {
      fs.writeFileSync(path.join(dir, "options.txt"), options);
    }
    return dir;
  }
  function readList(dir: string, key: string): string[] | undefined {
    const line = fs
      .readFileSync(path.join(dir, "options.txt"), "utf-8")
      .split(/\r?\n/)
      .find((l) => l.startsWith(`${key}:`));
    return line === undefined
      ? undefined
      : JSON.parse(line.substring(key.length + 1));
  }

  test("never creates options.txt: turning a pack on before the first Play is refused", () => {
    const dir = gameDir();
    expect(readSelectedResourcePacks(dir)).toEqual([]);
    setResourcePackSelected(dir, "Mine.zip", false);
    expect(() => setResourcePackSelected(dir, "Mine.zip", true)).toThrow(
      GameOptionsMissingError,
    );
    expect(fs.existsSync(path.join(dir, "options.txt"))).toBe(false);
  });

  test("turns a pack on below the server's packs and off again, keeping other lines and CRLF", () => {
    const dir = gameDir(
      'version:4556\r\nresourcePacks:["vanilla","file/Other.zip","file/Lampas.zip"]\r\nfov:0.5\r\n',
    );
    setResourcePackSelected(dir, "Mine.zip", true, {
      keepOnTop: ["Lampas.zip"],
    });
    expect(readList(dir, "resourcePacks")).toEqual([
      "vanilla",
      "file/Other.zip",
      "file/Mine.zip",
      "file/Lampas.zip",
    ]);
    const content = fs.readFileSync(path.join(dir, "options.txt"), "utf-8");
    expect(content).toStartWith("version:4556\r\n");
    expect(content).toEndWith("fov:0.5\r\n");
    expect(readList(dir, "incompatibleResourcePacks")).toBeUndefined();

    setResourcePackSelected(dir, "Mine.zip", false);
    expect(readSelectedResourcePacks(dir)).toEqual([
      "vanilla",
      "file/Other.zip",
      "file/Lampas.zip",
    ]);
  });

  test("a pack that is already on keeps its place", () => {
    const dir = gameDir(
      'resourcePacks:["vanilla","file/Mine.zip","file/Other.zip","file/Lampas.zip"]\n',
    );
    setResourcePackSelected(dir, "Mine.zip", true, {
      keepOnTop: ["Lampas.zip"],
    });
    expect(readList(dir, "resourcePacks")).toEqual([
      "vanilla",
      "file/Mine.zip",
      "file/Other.zip",
      "file/Lampas.zip",
    ]);
  });

  test("an incompatible pack is also listed in incompatibleResourcePacks, and leaves it when turned off", () => {
    const dir = gameDir('version:4556\nresourcePacks:["vanilla"]\n');
    setResourcePackSelected(dir, "Old.zip", true, { incompatible: true });
    expect(readList(dir, "resourcePacks")).toEqual(["vanilla", "file/Old.zip"]);
    expect(readList(dir, "incompatibleResourcePacks")).toEqual([
      "file/Old.zip",
    ]);
    expect(fs.readFileSync(path.join(dir, "options.txt"), "utf-8")).toEndWith(
      "\n",
    );

    setResourcePackSelected(dir, "Old.zip", false);
    expect(readList(dir, "resourcePacks")).toEqual(["vanilla"]);
    expect(readList(dir, "incompatibleResourcePacks")).toEqual([]);
  });

  test("a compatible pack is taken out of incompatibleResourcePacks, where Minecraft would skip it", () => {
    const dir = gameDir(
      'resourcePacks:["vanilla"]\nincompatibleResourcePacks:["file/Mine.zip","file/Other.zip"]\n',
    );
    setResourcePackSelected(dir, "Mine.zip", true);
    expect(readList(dir, "incompatibleResourcePacks")).toEqual([
      "file/Other.zip",
    ]);
  });

  test("a bare entry without file/ counts as the same pack", () => {
    const dir = gameDir('resourcePacks:["vanilla","Mine.zip"]\n');
    expect(
      isResourcePackSelected(readSelectedResourcePacks(dir)!, "Mine.zip"),
    ).toBe(true);
    setResourcePackSelected(dir, "Mine.zip", true, { incompatible: true });
    expect(readList(dir, "resourcePacks")).toEqual(["vanilla", "Mine.zip"]);
    expect(readList(dir, "incompatibleResourcePacks")).toEqual(["Mine.zip"]);
    setResourcePackSelected(dir, "Mine.zip", false);
    expect(readList(dir, "resourcePacks")).toEqual(["vanilla"]);
  });

  test("appends a resourcePacks line when options.txt has none", () => {
    const dir = gameDir("version:4556\nfov:0.5");
    setResourcePackSelected(dir, "Mine.zip", true);
    expect(readList(dir, "resourcePacks")).toEqual([
      "vanilla",
      "file/Mine.zip",
    ]);
    expect(fs.readFileSync(path.join(dir, "options.txt"), "utf-8")).toStartWith(
      "version:4556\nfov:0.5\n",
    );
  });

  test("refuses to rewrite a malformed pack line", () => {
    for (const original of [
      "resourcePacks:[not json\n",
      'resourcePacks:["vanilla"]\nincompatibleResourcePacks:{\n',
    ]) {
      const dir = gameDir(original);
      expect(() => setResourcePackSelected(dir, "Mine.zip", true)).toThrow(
        "can't be read",
      );
      expect(fs.readFileSync(path.join(dir, "options.txt"), "utf-8")).toBe(
        original,
      );
    }
    expect(readSelectedResourcePacks(gameDir("resourcePacks:[x\n"))).toBeNull();
  });
});

describe("resource pack archive check", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "lampas-rp-zip-"));
  function zip(
    name: string,
    files: Record<string, string>,
    level: 0 | 6 = 6,
  ): string {
    const target = path.join(dir, name);
    const entries: Record<string, Uint8Array> = {};
    for (const [entry, text] of Object.entries(files)) {
      entries[entry] = new TextEncoder().encode(text);
    }
    fs.writeFileSync(target, zipSync(entries, { level }));
    return target;
  }
  const mcmeta = (pack: object) =>
    JSON.stringify({ pack: { description: "x", ...pack } });

  test("lists the archive's entry names from the central directory", () => {
    const target = zip("List.zip", {
      "pack.mcmeta": "{}",
      "assets/minecraft/textures/block/stone.png": "x",
    });
    expect(listZipEntryNames(target).sort()).toEqual([
      "assets/minecraft/textures/block/stone.png",
      "pack.mcmeta",
    ]);
  });

  test("finds the directory behind an archive comment, even one holding an end signature", () => {
    const body = Buffer.from(zipSync({ "pack.mcmeta": new Uint8Array(2) }));
    for (const text of [
      "made by a pack editor",
      "trap PK\u0005\u0006 inside",
    ]) {
      const target = path.join(dir, "Comment.zip");
      const comment = Buffer.from(text, "latin1");
      const copy = Buffer.from(body);
      copy.writeUInt16LE(comment.length, copy.length - 2);
      fs.writeFileSync(target, Buffer.concat([copy, comment]));
      expect(listZipEntryNames(target)).toEqual(["pack.mcmeta"]);
    }
  });

  test("reads an archive with data prepended, as Java's ZipFile does", () => {
    const target = path.join(dir, "Prefixed.zip");
    const body = Buffer.from(
      zipSync({
        "pack.mcmeta": new TextEncoder().encode(mcmeta({ pack_format: 34 })),
      }),
    );
    fs.writeFileSync(target, Buffer.concat([Buffer.alloc(100, 7), body]));
    expect(listZipEntryNames(target)).toEqual(["pack.mcmeta"]);
    expect(readZipEntry(target, "pack.mcmeta")?.toString()).toContain("34");
  });

  test("a broken ZIP64 locator is reported as an invalid archive", () => {
    const target = path.join(dir, "Zip64.zip");
    const body = Buffer.from(zipSync({ "pack.mcmeta": new Uint8Array(2) }));
    const eocd = body.length - 22;
    body.writeUInt32LE(0xffffffff, eocd + 16);
    const locator = Buffer.alloc(20);
    locator.writeUInt32LE(0x07064b50, 0);
    locator.writeBigUInt64LE(0xffffffffffffffffn, 8);
    fs.writeFileSync(
      target,
      Buffer.concat([body.subarray(0, eocd), locator, body.subarray(eocd)]),
    );
    expect(() => listZipEntryNames(target)).toThrow("not a valid .zip archive");
  });

  test("reads stored and deflated pack.mcmeta", () => {
    for (const level of [0, 6] as const) {
      const target = zip(
        `Read${level}.zip`,
        { "pack.mcmeta": mcmeta({ pack_format: 46 }) },
        level,
      );
      expect(
        JSON.parse(readZipEntry(target, "pack.mcmeta")!.toString()),
      ).toEqual({
        pack: { description: "x", pack_format: 46 },
      });
      expect(readZipEntry(target, "missing.txt")).toBeNull();
    }
  });

  test("accepts a pack with pack.mcmeta at the top", () => {
    const target = zip("Good.zip", { "pack.mcmeta": "{}", "pack.png": "x" });
    expect(() => assertResourcePackArchive(target)).not.toThrow();
  });

  test("explains a pack zipped inside a folder", () => {
    const target = zip("Nested.zip", { "Nested/pack.mcmeta": "{}" });
    expect(() => assertResourcePackArchive(target)).toThrow(
      "pack.mcmeta inside a folder (Nested/)",
    );
  });

  test("points a shader pack to the Mods tab", () => {
    const target = zip("Shader.zip", { "shaders/final.fsh": "void main(){}" });
    expect(() => assertResourcePackArchive(target)).toThrow("is a shader pack");
  });

  test("rejects an archive without pack.mcmeta", () => {
    const target = zip("Empty.zip", { "readme.txt": "hi" });
    expect(() => assertResourcePackArchive(target)).toThrow(
      "has no pack.mcmeta",
    );
  });

  test("rejects names Minecraft would not list or the launcher could not manage", () => {
    const upper = zip("Loud.ZIP", { "pack.mcmeta": "{}" });
    expect(() => assertResourcePackArchive(upper)).toThrow("lowercase .zip");
    const dots = zip("Pack..v2.zip", { "pack.mcmeta": "{}" });
    expect(() => assertResourcePackArchive(dots)).toThrow('without ".."');
  });

  test("rejects a file that only starts like a ZIP", () => {
    const target = path.join(dir, "Header.zip");
    fs.writeFileSync(
      target,
      Buffer.concat([Buffer.from([0x50, 0x4b, 0x03, 0x04]), Buffer.alloc(26)]),
    );
    expect(() => listZipEntryNames(target)).toThrow("not a valid .zip archive");
  });
});

describe("resource pack format compatibility (26.2 is format 88.0)", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "lampas-rp-format-"));
  const game = gameResourcePackFormat("26.2");

  test("26.2 is format 88.0 and an unknown version has no format", () => {
    expect(game).toEqual([88, 0]);
    expect(gameResourcePackFormat("1.21.4")).toBeNull();
    expect(gameResourcePackFormat(undefined)).toBeNull();
  });

  test("reads min_format/max_format, supported_formats and pack_format as PackFormat does", () => {
    const parse = (pack: object) =>
      declaredPackFormats(
        JSON.stringify({ pack: { description: "", ...pack } }),
      );
    expect(parse({ min_format: 88, max_format: 88 })).toEqual({
      min: [88, 0],
      max: [88, 2147483647],
    });
    expect(parse({ min_format: [80, 1], max_format: [90, 0] })).toEqual({
      min: [80, 1],
      max: [90, 0],
    });
    expect(parse({ pack_format: 46, supported_formats: [42, 46] })).toEqual({
      min: [42, 0],
      max: [46, 0],
    });
    expect(
      parse({
        pack_format: 46,
        supported_formats: { min_inclusive: 34, max_inclusive: 46 },
      }),
    ).toEqual({ min: [34, 0], max: [46, 0] });
    expect(parse({ pack_format: 34 })).toEqual({ min: [34, 0], max: [34, 0] });
    // Formats past 64 need min_format and max_format.
    expect(parse({ pack_format: 88 })).toBeNull();
    expect(parse({ min_format: 88 })).toBeNull();
    expect(parse({ min_format: 90, max_format: 88 })).toBeNull();
    expect(declaredPackFormats("not json")).toBeNull();
  });

  test("compares the pack's range with the game's format", () => {
    const pack = (name: string, meta: object) => {
      const target = path.join(dir, name);
      fs.writeFileSync(
        target,
        zipSync({
          "pack.mcmeta": new TextEncoder().encode(
            JSON.stringify({ pack: { description: "", ...meta } }),
          ),
        }),
      );
      return target;
    };
    expect(
      resourcePackCompatibility(
        pack("a.zip", { min_format: 88, max_format: 88 }),
        game,
      ),
    ).toBe("compatible");
    expect(
      resourcePackCompatibility(pack("b.zip", { pack_format: 34 }), game),
    ).toBe("old");
    expect(
      resourcePackCompatibility(
        pack("c.zip", { min_format: 90, max_format: 91 }),
        game,
      ),
    ).toBe("new");
    expect(
      resourcePackCompatibility(pack("d.zip", { pack_format: 34 }), null),
    ).toBe("unknown");
    expect(resourcePackCompatibility(pack("e.zip", {}), game)).toBe("unknown");
  });
});
