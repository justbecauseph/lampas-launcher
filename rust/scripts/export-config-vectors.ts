import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

// Mock electron before importing launcher modules that initialize Logger
const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "lampas-vec-export-"));
const userDataDir = path.join(tmpRoot, "user-data");
fs.mkdirSync(userDataDir, { recursive: true });

Bun.plugin({
  name: "mock-electron",
  setup(build) {
    build.onLoad({ filter: /node_modules[\\/]electron[\\/]index\.js$/ }, () => ({
      exports: {
        app: {
          getPath: () => userDataDir,
          getName: () => "Lampas Launcher",
          getVersion: () => "2.0.0",
        },
        shell: { openPath: async () => "" },
      },
      loader: "object",
    }));
  },
});

const repoRoot = "C:\\Users\\markj\\source\\repos\\lampas-launcher";
const { AdapterRegistry } = await import(
  path.join(repoRoot, "src/config-patches/registry.ts")
);
const { planKeybindRewrite } = await import(
  path.join(repoRoot, "src/config-patches/keybind-lines.ts")
);
const { reconcileConfigPatches } = await import(
  path.join(repoRoot, "src/config-patches/reconciler.ts")
);

interface AdapterVector {
  id: string;
  adapter: string;
  source: string;
  operations: any[];
  expectError: boolean;
  expectedErrorSubstring?: string;
  expectedChanged?: boolean;
  expectedOutput?: string;
}

interface KeybindVector {
  id: string;
  source: string;
  updates: Array<{ key: string; value: string }>;
  expectedChanged: boolean;
  expectedOutput: string;
  expectedMalformedKey?: string;
  expectedMissingVersionForAppend?: string;
}

interface ReconcilerVector {
  id: string;
  initialFiles: Record<string, string>;
  patches: any[];
  disabledModIds: string[];
  prevApplied: Record<string, { revision: number; appliedAt: string }>;
  expectError: boolean;
  expectedErrorSubstring?: string;
  expectedAppliedCount?: number;
  expectedUnchangedCount?: number;
  expectedDeferredCount?: number;
  expectedFiles?: Record<string, string | null>;
  expectedAppliedIds?: string[];
}

function runAdapterCase(
  id: string,
  adapterName: string,
  source: string,
  operations: any[],
): AdapterVector {
  try {
    const adapter = AdapterRegistry.get(adapterName);
    adapter.validate(source);
    const res = adapter.apply(source, operations);
    adapter.validate(res.output);
    return {
      id,
      adapter: adapterName,
      source,
      operations,
      expectError: false,
      expectedChanged: res.changed,
      expectedOutput: res.output,
    };
  } catch (err: any) {
    return {
      id,
      adapter: adapterName,
      source,
      operations,
      expectError: true,
      expectedErrorSubstring: String(err?.message ?? err),
    };
  }
}

function runKeybindCase(
  id: string,
  source: string,
  updates: Array<{ key: string; value: string }>,
): KeybindVector {
  const plan = planKeybindRewrite(source, updates);
  return {
    id,
    source,
    updates,
    expectedChanged: plan.changed,
    expectedOutput: plan.output,
    ...(plan.malformedKey !== undefined
      ? { expectedMalformedKey: plan.malformedKey }
      : {}),
    ...(plan.missingVersionForAppend !== undefined
      ? { expectedMissingVersionForAppend: plan.missingVersionForAppend }
      : {}),
  };
}

async function runReconcilerCase(
  id: string,
  initialFiles: Record<string, string>,
  patches: any[],
  disabledModIds: string[] = [],
  prevApplied: Record<string, { revision: number; appliedAt: string }> = {},
): Promise<ReconcilerVector> {
  const gameDir = fs.mkdtempSync(path.join(tmpRoot, "game-"));
  for (const [rel, content] of Object.entries(initialFiles)) {
    const full = path.join(gameDir, rel);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, content, "utf-8");
  }

  try {
    const res = await reconcileConfigPatches({
      gameDir,
      patches,
      prevState: {
        pack: "Lampas 2",
        version: "2.0.0",
        installedAt: "2026-01-01T00:00:00.000Z",
        appliedConfigPatches: prevApplied,
        files: {},
      },
      disabledModIds: new Set(disabledModIds),
    });

    const expectedFiles: Record<string, string | null> = {};
    for (const rel of Object.keys(initialFiles)) {
      const full = path.join(gameDir, rel);
      expectedFiles[rel] = fs.existsSync(full)
        ? fs.readFileSync(full, "utf-8")
        : null;
    }
    for (const p of patches) {
      const full = path.join(gameDir, p.path);
      expectedFiles[p.path] = fs.existsSync(full)
        ? fs.readFileSync(full, "utf-8")
        : null;
    }

    return {
      id,
      initialFiles,
      patches,
      disabledModIds,
      prevApplied,
      expectError: false,
      expectedAppliedCount: res.appliedCount,
      expectedUnchangedCount: res.unchangedCount,
      expectedDeferredCount: res.deferredCount,
      expectedFiles,
      expectedAppliedIds: Object.keys(res.appliedState).sort(),
    };
  } catch (err: any) {
    return {
      id,
      initialFiles,
      patches,
      disabledModIds,
      prevApplied,
      expectError: true,
      expectedErrorSubstring: String(err?.message ?? err),
    };
  }
}

const adapterVectors: AdapterVector[] = [
  // JSON / JSONC (8 cases)
  runAdapterCase(
    "json-basic-set",
    "json",
    `{\n  "volume": 0.42,\n  "chatTabs": true,\n  "hypixelOnlyChatTabs": true,\n  "someUserThing": "banana"\n}`,
    [{ op: "set", path: ["hypixelOnlyChatTabs"], value: false }],
  ),
  runAdapterCase(
    "jsonc-comments-preserved",
    "jsonc",
    `// Top-level configuration header\n{\n  // Audio volume preference\n  "volume": 0.42,\n\n  /* Chat settings section */\n  "chatTabs": true,\n  /* Only show tabs on Hypixel server */\n  "hypixelOnlyChatTabs": true,\n\n  // Custom user setting\n  "someUserThing": "banana"\n}\n`,
    [{ op: "set", path: ["hypixelOnlyChatTabs"], value: false }],
  ),
  runAdapterCase(
    "jsonc-trailing-comma-and-nested",
    "jsonc",
    `{\n  // nested section\n  "hud": {\n    "scale": 1.0,\n  },\n}\n`,
    [
      { op: "set", path: ["hud", "scale"], value: 1.5 },
      { op: "set", path: ["hud", "showFps"], value: true },
    ],
  ),
  runAdapterCase(
    "json-idempotent",
    "json",
    `{\n  "volume": 0.42,\n  "hypixelOnlyChatTabs": false\n}`,
    [{ op: "set", path: ["hypixelOnlyChatTabs"], value: false }],
  ),
  runAdapterCase(
    "json-remove-key",
    "json",
    `{\n  "keepMe": 123,\n  // delete this\n  "removeMe": "bye"\n}`,
    [{ op: "remove", path: ["removeMe"] }],
  ),
  runAdapterCase("json-create-from-empty", "json", "", [
    { op: "set", path: ["a", "b"], value: [1, 2, 3] },
  ]),
  runAdapterCase("json-invalid-syntax-error", "json", `{"broken": `, [
    { op: "set", path: ["a"], value: 1 },
  ]),
  runAdapterCase("json5-unsupported-error", "json5", `{"a": 1}`, [
    { op: "set", path: ["a"], value: 2 },
  ]),

  // TOML (7 cases)
  runAdapterCase(
    "toml-comments-and-tables",
    "toml",
    `# Global Pack TOML Header\nversion = 1 # file version\n\n# Chat module configuration\n[chat.tabs]\n# Whether chat tabs are enabled\nenabled = true\n# Hypixel-only chat tabs toggle\nhypixelOnly = true # inline comment here\nmaxTabs = 8\n\n# Another table that must be completely untouched\n[audio.effects]\nvolume = 0.8\nspatial = true\n`,
    [{ op: "set", path: ["chat", "tabs", "hypixelOnly"], value: false }],
  ),
  runAdapterCase(
    "toml-idempotent",
    "toml",
    `[chat.tabs]\nhypixelOnly = false # inline comment here\n`,
    [{ op: "set", path: ["chat", "tabs", "hypixelOnly"], value: false }],
  ),
  runAdapterCase(
    "toml-remove-key",
    "toml",
    `[mod.settings]\nkeepMe = true\nremoveMe = "obsolete" # to be removed\nalsoKeepMe = 100\n`,
    [{ op: "remove", path: ["mod", "settings", "removeMe"] }],
  ),
  runAdapterCase(
    "toml-crlf-set",
    "toml",
    "[general]\r\ndebug = true\r\nlevel = 5\r\n",
    [{ op: "set", path: ["general", "debug"], value: false }],
  ),
  runAdapterCase(
    "toml-crlf-remove",
    "toml",
    "[general]\r\ndebug = true\r\nlevel = 5\r\n",
    [{ op: "remove", path: ["general", "level"] }],
  ),
  runAdapterCase(
    "toml-crlf-new-section",
    "toml",
    "[general]\r\ndebug = true\r\nlevel = 5\r\n",
    [{ op: "set", path: ["audio", "volume"], value: 0.5 }],
  ),
  runAdapterCase("toml-invalid-syntax-error", "toml", "[general\ndebug = true", [
    { op: "set", path: ["general", "debug"], value: false },
  ]),

  // YAML (7 cases)
  runAdapterCase(
    "yaml-comments-and-lists",
    "yaml",
    `# Server Configuration Header\nserver:\n  # Network port\n  port: 8080 # default port\n\n  # Enable debug mode\n  debug: false\n\n# User chat preferences\nchat:\n  tabs:\n    # Hypixel chat tabs flag\n    hypixelOnly: true\n    maxTabs: 5\n\nunrelated:\n  customUserList:\n    - alpha\n    - beta\n`,
    [{ op: "set", path: ["chat", "tabs", "hypixelOnly"], value: false }],
  ),
  runAdapterCase(
    "yaml-idempotent",
    "yaml",
    `chat:\n  tabs:\n    # Hypixel chat tabs flag\n    hypixelOnly: false\n`,
    [{ op: "set", path: ["chat", "tabs", "hypixelOnly"], value: false }],
  ),
  runAdapterCase(
    "yaml-add-nested-key",
    "yaml",
    `# Header comment\nserver:\n  port: 25565\n`,
    [{ op: "set", path: ["server", "motd"], value: "Maraha" }],
  ),
  runAdapterCase(
    "yaml-remove-key",
    "yaml",
    `server:\n  port: 25565\n  # remove below\n  oldFlag: true\n  keep: yes\n`,
    [{ op: "remove", path: ["server", "oldFlag"] }],
  ),
  runAdapterCase("yaml-create-from-empty", "yaml", "", [
    { op: "set", path: ["a", "b"], value: 42 },
  ]),
  runAdapterCase(
    "yaml-crlf-preserve",
    "yaml",
    "# comment\r\nserver:\r\n  port: 8080\r\n",
    [{ op: "set", path: ["server", "port"], value: 9090 }],
  ),
  runAdapterCase("yaml-invalid-syntax-error", "yaml", "a: [unclosed", [
    { op: "set", path: ["a"], value: 1 },
  ]),

  // INI (6 cases)
  runAdapterCase(
    "ini-comments-case-insensitive",
    "ini",
    `; Header comment\n[General]\n# keep this comment\nDebug = true\nVolume: 0.8\n\n[Other]\nfoo = bar\n`,
    [{ op: "set", path: ["general", "debug"], value: false }],
  ),
  runAdapterCase(
    "ini-append-existing-section",
    "ini",
    `[General]\ndebug=true\n\n[Other]\nfoo=bar\n`,
    [{ op: "set", path: ["General", "maxFps"], value: 144 }],
  ),
  runAdapterCase(
    "ini-append-new-section-crlf",
    "ini",
    "[General]\r\ndebug=true\r\n",
    [{ op: "set", path: ["Audio", "volume"], value: 0.5 }],
  ),
  runAdapterCase(
    "ini-remove-key",
    "ini",
    `[General]\ndebug=true\nobsolete=1\nkeep=2\n`,
    [{ op: "remove", path: ["General", "obsolete"] }],
  ),
  runAdapterCase(
    "ini-idempotent",
    "ini",
    `[General]\ndebug = false\n`,
    [{ op: "set", path: ["General", "debug"], value: false }],
  ),
  runAdapterCase("ini-null-byte-error", "ini", "a=1\0b=2", [
    { op: "set", path: ["a"], value: 2 },
  ]),

  // Properties (8 cases)
  runAdapterCase(
    "props-comments-and-delimiters",
    "properties",
    `# Minecraft Server Properties\n# Generated automatically\n\nserver-port = 25565\nenable-rcon: false\nhypixelOnlyChatTabs=true\n\n# End\n`,
    [{ op: "set", path: ["hypixelOnlyChatTabs"], value: false }],
  ),
  runAdapterCase(
    "props-continuation-set",
    "properties",
    "a=1\nkey=a,\\\n    b\nother=2\n",
    [{ op: "set", path: ["key"], value: "x" }],
  ),
  runAdapterCase(
    "props-continuation-remove",
    "properties",
    "a=1\nkey=a,\\\n    b\nother=2\n",
    [{ op: "remove", path: ["key"] }],
  ),
  runAdapterCase(
    "props-continuation-shadow-key",
    "properties",
    "key=a,\\\n    other=9\nother=2\n",
    [{ op: "set", path: ["other"], value: "5" }],
  ),
  runAdapterCase(
    "props-append-colon-space-style",
    "properties",
    "# header\nfirst: 1\n",
    [{ op: "set", path: ["second"], value: "2" }],
  ),
  runAdapterCase(
    "props-append-after-trailing-continuation",
    "properties",
    "first=a,\\\n    b",
    [{ op: "set", path: ["second"], value: "2" }],
  ),
  runAdapterCase("props-reject-odd-backslash-value", "properties", "a=1\n", [
    { op: "set", path: ["a"], value: "bad\\" },
  ]),
  runAdapterCase("props-null-byte-error", "properties", "a=1\0", [
    { op: "set", path: ["a"], value: "2" },
  ]),

  // Text (5 cases)
  runAdapterCase(
    "text-replace-literal",
    "text",
    "line1\nfoo=old\nline3\n",
    [
      {
        op: "replaceLiteral",
        search: "foo=old",
        replacement: "foo=new",
        expectedMatches: 1,
      },
    ],
  ),
  runAdapterCase(
    "text-idempotent-already-replaced",
    "text",
    "line1\nfoo=new\nline3\n",
    [
      {
        op: "replaceLiteral",
        search: "foo=old",
        replacement: "foo=new",
        expectedMatches: 1,
      },
    ],
  ),
  runAdapterCase(
    "text-idempotent-empty-replacement",
    "text",
    "line1\nline3\n",
    [
      {
        op: "replaceLiteral",
        search: "remove-me\n",
        replacement: "",
        expectedMatches: 1,
      },
    ],
  ),
  runAdapterCase("text-mismatch-count-error", "text", "foo\nfoo\n", [
    {
      op: "replaceLiteral",
      search: "foo",
      replacement: "bar",
      expectedMatches: 1,
    },
  ]),
  runAdapterCase("text-set-op-unsupported-error", "text", "hello", [
    { op: "set", path: ["a"], value: "b" },
  ]),
];

const keybindVectors: KeybindVector[] = [
  runKeybindCase("kb-append-1344", "version:1344\n", [
    { key: "key_a", value: "key.keyboard.x" },
  ]),
  runKeybindCase("kb-defer-space-version", "version: 4903\nguiScale:2\n", [
    { key: "key_a", value: "key.keyboard.x" },
  ]),
  runKeybindCase("kb-defer-low-version", "version:1343\nguiScale:2\n", [
    { key: "key_a", value: "key.keyboard.x" },
  ]),
  runKeybindCase("kb-rewrite-without-version", "key_a:key.keyboard.y\n", [
    { key: "key_a", value: "key.keyboard.x" },
  ]),
  runKeybindCase(
    "kb-duplicate-updates-last-wins",
    "version:4903\nkey_a:key.keyboard.q\n",
    [
      { key: "key_a", value: "key.keyboard.x" },
      { key: "key_a", value: "key.keyboard.y" },
    ],
  ),
  runKeybindCase(
    "kb-malformed-cr-defers",
    "version:4903\nkey_a:key.keyboard.a\nkey_a:key.keyboard.b\rjunk\n",
    [{ key: "key_a", value: "key.keyboard.x" }],
  ),
  runKeybindCase(
    "kb-crlf-preserve-no-trailing-nl",
    "version:4903\r\nguiScale:2",
    [{ key: "key_a", value: "key.keyboard.x" }],
  ),
];

const reconcilerVectors: ReconcilerVector[] = [
  await runReconcilerCase(
    "rec-mod-disabled-defers-before-once",
    { "config/mod.json": `{"a": true}\n` },
    [
      {
        id: "mod-patch",
        revision: 1,
        path: "config/mod.json",
        adapter: "json",
        mode: "once",
        missingFile: "defer",
        modId: "disabled-mod",
        operations: [{ op: "set", path: ["a"], value: false }],
      },
    ],
    ["disabled-mod"],
  ),
  await runReconcilerCase(
    "rec-once-skips-when-already-applied",
    { "config/once.json": `{"a": true}\n` },
    [
      {
        id: "once-patch",
        revision: 2,
        path: "config/once.json",
        adapter: "json",
        mode: "once",
        missingFile: "defer",
        operations: [{ op: "set", path: ["a"], value: false }],
      },
    ],
    [],
    { "once-patch": { revision: 2, appliedAt: "2026-01-01T00:00:00.000Z" } },
  ),
  await runReconcilerCase(
    "rec-missing-create-toml",
    {},
    [
      {
        id: "create-toml",
        revision: 1,
        path: "config/new.toml",
        adapter: "toml",
        mode: "once",
        missingFile: "create",
        operations: [{ op: "set", path: ["general", "enabled"], value: true }],
      },
    ],
  ),
  await runReconcilerCase(
    "rec-protected-path-rejected",
    { "saves/world/level.dat": "x" },
    [
      {
        id: "bad-path",
        revision: 1,
        path: "saves/world/level.dat",
        adapter: "text",
        mode: "enforce",
        missingFile: "defer",
        operations: [
          {
            op: "replaceLiteral",
            search: "x",
            replacement: "y",
            expectedMatches: 1,
          },
        ],
      },
    ],
  ),
  await runReconcilerCase(
    "rec-options-keybind-allowed",
    { "options.txt": "version:4903\nkey_key.jump:key.keyboard.space\n" },
    [
      {
        id: "kb-jump",
        revision: 1,
        path: "options.txt",
        adapter: "properties",
        mode: "once",
        missingFile: "defer",
        operations: [
          { op: "set", path: ["key_key.jump"], value: "key.keyboard.w" },
        ],
      },
    ],
  ),
];

const outPath =
  "C:\\Users\\markj\\source\\repos\\lampas-launcher-gpui\\rust\\crates\\lampas-launcher-core\\tests\\fixtures\\config_patch_vectors.json";
fs.mkdirSync(path.dirname(outPath), { recursive: true });
fs.writeFileSync(
  outPath,
  JSON.stringify(
    {
      generatedAt: new Date().toISOString(),
      adapterVectors,
      keybindVectors,
      reconcilerVectors,
    },
    null,
    2,
  ) + "\n",
  "utf-8",
);

fs.rmSync(tmpRoot, { recursive: true, force: true });
console.log(
  `Exported ${adapterVectors.length} adapter vectors, ${keybindVectors.length} keybind vectors, ${reconcilerVectors.length} reconciler vectors.`,
);
