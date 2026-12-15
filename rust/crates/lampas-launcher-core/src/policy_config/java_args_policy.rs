use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JavaArgClassification {
    pub has_launch_target_override: bool,
    pub is_privileged: bool,
    pub launch_target_violations: Vec<String>,
    pub privileged_reasons: Vec<String>,
}

static ORDINARY_SYSTEM_PROPERTIES: LazyLock<HashMap<&'static str, Regex>> = LazyLock::new(|| {
    let mut map = HashMap::new();
    let ident = Regex::new(r"^[a-zA-Z0-9_-]+$").unwrap();
    let bool_re = Regex::new(r"(?i)^(?:true|false)$").unwrap();
    let digits = Regex::new(r"^\d+$").unwrap();

    map.insert("file.encoding", ident.clone());
    map.insert("sun.stdout.encoding", ident.clone());
    map.insert("sun.stderr.encoding", ident);
    map.insert(
        "user.language",
        Regex::new(r"^[a-zA-Z]{2,3}(?:-[a-zA-Z]{2,3})?$").unwrap(),
    );
    map.insert("user.country", Regex::new(r"^[a-zA-Z]{2,3}$").unwrap());
    map.insert("java.awt.headless", bool_re.clone());
    map.insert("org.lwjgl.util.Debug", bool_re.clone());
    map.insert("org.lwjgl.opengl.Window.undecorated", bool_re.clone());
    map.insert("sun.java2d.opengl", bool_re.clone());
    map.insert("sun.java2d.d3d", bool_re.clone());
    map.insert("sun.java2d.noddraw", bool_re.clone());
    map.insert("sun.rmi.dgc.client.gcInterval", digits.clone());
    map.insert("sun.rmi.dgc.server.gcInterval", digits);
    map.insert("fabric.disableTelemetry", bool_re);
    map
});

static LAUNCH_AUTHORITY_PROPERTY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:(?:fabric|quilt|forge|neoforge)\.(?:addMods|modsFolder|disabledMods|modDir|customModDir|libraryPath)|java\.library\.path|org\.lwjgl\.librarypath|minecraft\.applet\.TargetDirectory|minecraft\.launcher\.(?:brand|version)|java\.system\.class\.loader|java\.class\.path|jdk\.module\..+|com\.sun\.management\..+|java\.rmi\.server\..+|java\.security\..+|lampas\..+)$",
    )
    .unwrap()
});

static ORDINARY_MEMORY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^-X(ms|mx|ss|mn)[0-9]+[kKmMgGtT]?$").unwrap());
static ORDINARY_XX_MEMORY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^-XX:(MaxMetaspaceSize|MetaspaceSize|MaxDirectMemorySize|CompressedClassSpaceSize)=[0-9]+[kKmMgGtT]?$",
    )
    .unwrap()
});
static ORDINARY_GC_SELECTION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^-XX:[+-](UseG1GC|UseZGC|UseShenandoahGC|UseParallelGC|UseSerialGC|UseStringDeduplication|ParallelRefProcEnabled|AlwaysPreTouch|DisableExplicitGC|UnlockExperimentalVMOptions|OptimizeStringConcat|UseFastAccessorMethods|AggressiveOpts)$",
    )
    .unwrap()
});
static ORDINARY_GC_NUMERIC_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^-XX:(G1ReservePercent|InitiatingHeapOccupancyPercent|G1HeapRegionSize|MaxGCPauseMillis|ConcGCThreads|ParallelGCThreads|G1NewSizePercent|G1MaxNewSizePercent|SurvivorRatio|TargetSurvivorRatio|MaxTenuringThreshold|G1MixedGCCountTarget|G1MixedGCLiveThresholdPercent|G1HeapWastePercent|NewRatio)=[0-9]+[kKmMgGtT]?$",
    )
    .unwrap()
});
static ORDINARY_GC_EXTRA_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^-XX:(ZAllocationSpikeTolerance=[0-9.]+|ShenandoahGCHeuristics=(adaptive|compact|passive))$",
    )
    .unwrap()
});
static ORDINARY_GENERAL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(-server|-client|-showversion)$").unwrap());
static AT_PREFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[=;:\s])@").unwrap());
static MODULE_OPT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(--upgrade-module-path|--patch-module|--add-modules|--add-exports|--add-opens|--add-reads|--limit-modules)(?:=(.*))?$",
    )
    .unwrap()
});
static DIAGNOSTIC_XX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^-XX:(OnError|OnOutOfMemoryError|ErrorFile|HeapDumpPath|LogFile|NativeMemoryTracking)=",
    )
    .unwrap()
});

pub fn parse_java_args(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for ch in raw.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && !in_single {
            escaped = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            continue;
        }
        if ch.is_whitespace() && !in_single && !in_double {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }

    if escaped {
        current.push('\\');
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

pub fn is_ordinary_tuning_option(token: &str) -> bool {
    let trimmed = token.trim();
    if ORDINARY_MEMORY_RE.is_match(trimmed)
        || ORDINARY_XX_MEMORY_RE.is_match(trimmed)
        || ORDINARY_GC_SELECTION_RE.is_match(trimmed)
        || ORDINARY_GC_NUMERIC_RE.is_match(trimmed)
        || ORDINARY_GC_EXTRA_RE.is_match(trimmed)
        || ORDINARY_GENERAL_RE.is_match(trimmed)
    {
        return true;
    }

    if let Some(rest) = trimmed.strip_prefix("-D") {
        let (prop, val) = match rest.split_once('=') {
            Some((p, v)) => (p, v),
            None => (rest, ""),
        };
        if let Some(allowed) = ORDINARY_SYSTEM_PROPERTIES.get(prop) {
            return allowed.is_match(val);
        }
    }

    false
}

pub fn is_launch_target_token(token: &str) -> bool {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('@') || AT_PREFIX_RE.is_match(trimmed) {
        return true;
    }
    if !trimmed.starts_with('-') {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "-jar"
        || lower.starts_with("-jar=")
        || lower == "--source"
        || lower.starts_with("--source=")
        || lower == "-m"
        || lower.starts_with("-m=")
        || lower == "--module"
        || lower.starts_with("--module=")
    {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix("-D") {
        let prop = rest.split('=').next().unwrap_or("");
        if LAUNCH_AUTHORITY_PROPERTY_RE.is_match(prop) {
            return true;
        }
    }
    false
}

fn record_launch_violation(
    out: &mut JavaArgClassification,
    token_str: &str,
    reason: String,
) {
    out.has_launch_target_override = true;
    out.is_privileged = true;
    if !out.launch_target_violations.iter().any(|t| t == token_str) {
        out.launch_target_violations.push(token_str.to_string());
    }
    out.privileged_reasons.push(reason);
}

fn validate_and_consume_operand(
    tokens: &[String],
    i: &mut usize,
    out: &mut JavaArgClassification,
    opt_name: &str,
) {
    if *i < tokens.len() {
        let operand = tokens[*i].trim();
        *i += 1;
        if operand.starts_with('@') || AT_PREFIX_RE.is_match(operand) {
            record_launch_violation(
                out,
                operand,
                format!("Argument file (@argfile) as operand to '{opt_name}': '{operand}'"),
            );
        }
    } else {
        record_launch_violation(
            out,
            opt_name,
            format!("Missing operand for '{opt_name}'"),
        );
    }
}

fn validate_equals_operand(
    out: &mut JavaArgClassification,
    opt_name: &str,
    token_str: &str,
) {
    if let Some((_, val)) = token_str.split_once('=') {
        let val = val.trim();
        if val.starts_with('@') || AT_PREFIX_RE.is_match(val) {
            record_launch_violation(
                out,
                token_str,
                format!("Argument file (@argfile) in '{opt_name}': '{token_str}'"),
            );
        }
    }
}

pub fn classify_java_args(tokens: &[String]) -> JavaArgClassification {
    let mut out = JavaArgClassification::default();

    for raw_token in tokens {
        let t = raw_token.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with('@') || AT_PREFIX_RE.is_match(t) {
            record_launch_violation(&mut out, t, format!("Argument file (@argfile): '{t}'"));
        }
    }

    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i].trim();
        i += 1;
        if token.is_empty() {
            continue;
        }

        if token.starts_with('@') {
            record_launch_violation(
                &mut out,
                token,
                format!("Argument file (@argfile): '{token}'"),
            );
            continue;
        }

        if token == "-jar" {
            record_launch_violation(
                &mut out,
                token,
                format!("Launch target override (-jar): '{token}'"),
            );
            validate_and_consume_operand(tokens, &mut i, &mut out, token);
            continue;
        }
        if token.starts_with("-jar=") {
            record_launch_violation(
                &mut out,
                token,
                format!("Launch target override (-jar): '{token}'"),
            );
            validate_equals_operand(&mut out, "-jar", token);
            continue;
        }

        if token == "-m" || token == "--module" {
            record_launch_violation(
                &mut out,
                token,
                format!("Module launch target override: '{token}'"),
            );
            validate_and_consume_operand(tokens, &mut i, &mut out, token);
            continue;
        }
        if token.starts_with("-m=") || token.starts_with("--module=") {
            record_launch_violation(
                &mut out,
                token,
                format!("Module launch target override: '{token}'"),
            );
            let opt = token.split('=').next().unwrap_or(token);
            validate_equals_operand(&mut out, opt, token);
            continue;
        }

        if token == "--source" {
            record_launch_violation(
                &mut out,
                token,
                format!("Source launch target override: '{token}'"),
            );
            validate_and_consume_operand(tokens, &mut i, &mut out, token);
            continue;
        }
        if token.starts_with("--source=") {
            record_launch_violation(
                &mut out,
                token,
                format!("Source launch target override: '{token}'"),
            );
            validate_equals_operand(&mut out, "--source", token);
            continue;
        }

        if !token.starts_with('-') {
            record_launch_violation(
                &mut out,
                token,
                format!("Positional launch target override: '{token}'"),
            );
            continue;
        }

        if token == "-cp" || token == "-classpath" || token == "--class-path" {
            out.is_privileged = true;
            out.privileged_reasons
                .push(format!("Classpath override: '{token}'"));
            validate_and_consume_operand(tokens, &mut i, &mut out, token);
            continue;
        }
        if token.starts_with("-cp=")
            || token.starts_with("-classpath=")
            || token.starts_with("--class-path=")
        {
            out.is_privileged = true;
            out.privileged_reasons
                .push(format!("Classpath override: '{token}'"));
            let opt = token.split('=').next().unwrap_or(token);
            validate_equals_operand(&mut out, opt, token);
            continue;
        }

        if token == "-p" || token == "--module-path" {
            out.is_privileged = true;
            out.privileged_reasons
                .push(format!("Module path override: '{token}'"));
            validate_and_consume_operand(tokens, &mut i, &mut out, token);
            continue;
        }
        if token.starts_with("-p=") || token.starts_with("--module-path=") {
            out.is_privileged = true;
            out.privileged_reasons
                .push(format!("Module path override: '{token}'"));
            let opt = token.split('=').next().unwrap_or(token);
            validate_equals_operand(&mut out, opt, token);
            continue;
        }

        if let Some(caps) = MODULE_OPT_RE.captures(token) {
            out.is_privileged = true;
            out.privileged_reasons
                .push(format!("Module configuration override: '{token}'"));
            let opt = &caps[1];
            if caps.get(2).is_none() {
                validate_and_consume_operand(tokens, &mut i, &mut out, opt);
            } else {
                validate_equals_operand(&mut out, opt, token);
            }
            continue;
        }

        let lower = token.to_ascii_lowercase();
        if lower.starts_with("-javaagent:") {
            out.is_privileged = true;
            out.privileged_reasons.push(format!("Java agent: '{token}'"));
            continue;
        }
        if lower == "-agentlib" || lower.starts_with("-agentlib:") {
            out.is_privileged = true;
            out.privileged_reasons
                .push(format!("Native agent library: '{token}'"));
            continue;
        }
        if lower == "-agentpath" || lower.starts_with("-agentpath:") {
            out.is_privileged = true;
            out.privileged_reasons
                .push(format!("Native agent path: '{token}'"));
            continue;
        }
        if lower.starts_with("-xbootclasspath") {
            out.is_privileged = true;
            out.privileged_reasons
                .push(format!("Bootstrap classpath override: '{token}'"));
            continue;
        }
        if lower.starts_with("-xrunjdwp:") || lower == "-xdebug" {
            out.is_privileged = true;
            out.privileged_reasons
                .push(format!("JVM debugger hook: '{token}'"));
            continue;
        }
        if DIAGNOSTIC_XX_RE.is_match(token) {
            out.is_privileged = true;
            out.privileged_reasons
                .push(format!("JVM diagnostic/command hook: '{token}'"));
            continue;
        }

        if let Some(rest) = token.strip_prefix("-D") {
            if !rest.is_empty() {
                let (prop_name, prop_val) = match rest.split_once('=') {
                    Some((p, v)) => (p, v),
                    None => (rest, ""),
                };
                if LAUNCH_AUTHORITY_PROPERTY_RE.is_match(prop_name) {
                    record_launch_violation(
                        &mut out,
                        token,
                        format!("Launch authority property override: '{token}'"),
                    );
                    continue;
                }
                if let Some(allowed) = ORDINARY_SYSTEM_PROPERTIES.get(prop_name) {
                    if allowed.is_match(prop_val) {
                        continue;
                    }
                }
                out.is_privileged = true;
                out.privileged_reasons
                    .push(format!("Unreviewed or sensitive system property: '{token}'"));
                continue;
            }
        }

        if is_ordinary_tuning_option(token) {
            continue;
        }

        out.is_privileged = true;
        out.privileged_reasons
            .push(format!("Unreviewed or sensitive JVM option: '{token}'"));
    }

    out
}

pub fn is_privileged_java_arg(arg: &str) -> bool {
    let c = classify_java_args(&[arg.to_string()]);
    c.is_privileged || c.has_launch_target_override
}
