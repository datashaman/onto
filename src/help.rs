struct Command {
    group: &'static str,
    name: &'static str,
    summary: &'static str,
    forms: &'static [&'static str],
    example: &'static str,
}

const COMMANDS: &[Command] = &[
    Command {
        group: "Get started",
        name: "demo",
        summary: "Try a temporary project without changing your files.",
        forms: &["[--interactive [--output FILE]]"],
        example: "",
    },
    Command {
        group: "Get started",
        name: "init",
        summary: "Create a local project or discover data.",
        forms: &[
            "--guided <directory>",
            "[--playground]",
            "<Google Sheets URL>",
            "--guided <./FILE.xlsx|sheets://alias|database> [--schema NAME]",
            "<directory> [Object=key ...]",
            "--draft NAME SOURCE [scripted discovery options]",
            "<./FILE.xlsx|sheets://alias> [--sheet NAME ...] [Object=key ...]",
            "https://host/path --alias NAME [--auth bearer|api_key|none] [--items FIELD] [--object NAME] [--cursor PARAM FIELD | --offset PARAM LIMIT SIZE | --next FIELD PARAM] [Object=key]",
            "sqlite://./FILE [--table NAME ...]",
            "<postgres|mysql|mariadb>://alias --schema NAME [--table NAME ...]",
        ],
        example: "--guided ./data",
    },
    Command {
        group: "Get started",
        name: "auth",
        summary: "Manage Google Sheets sign-in.",
        forms: &["<login|status|logout> google"],
        example: "status google",
    },
    Command {
        group: "Get started",
        name: "author",
        summary: "Open the local editor and export a draft.",
        forms: &["[--assist [--new]]"],
        example: "",
    },
    Command {
        group: "Get started",
        name: "doctor",
        summary: "Check configuration, probe connections, preflight a shared candidate or scan source ACLs.",
        forms: &["[--connect|--preflight|--data]"],
        example: "",
    },
    Command {
        group: "Check access",
        name: "test",
        summary: "Run policy, metric or SQL transform checks.",
        forms: &["", "metrics [--details]", "transforms"],
        example: "",
    },
    Command {
        group: "Check access",
        name: "metrics",
        summary: "List metric definitions visible to a purpose as JSON.",
        forms: &["<purpose>"],
        example: "dashboard",
    },
    Command {
        group: "Check access",
        name: "explain",
        summary: "Explain a field grant or denial.",
        forms: &["<purpose> <Object.field>"],
        example: "local Customer.phone",
    },
    Command {
        group: "Check access",
        name: "policies",
        summary: "Print generated Cedar policies.",
        forms: &[""],
        example: "",
    },
    Command {
        group: "Check access",
        name: "compare",
        summary: "Compare two purposes offline.",
        forms: &["<left-purpose> <right-purpose> [--json]"],
        example: "support steward",
    },
    Command {
        group: "Check access",
        name: "diff",
        summary: "Review policy changes against a revision or file.",
        forms: &["<revision | --from FILE> [--json] [--check] [--details]"],
        example: "--from previous.yaml",
    },
    Command {
        group: "Read and change records",
        name: "get",
        summary: "Read one record by key.",
        forms: &["<purpose> <Object> <key> [justification] [--at VERSION]"],
        example: "local Customer 001",
    },
    Command {
        group: "Read and change records",
        name: "query",
        summary: "Run read-only SQL.",
        forms: &["<purpose> <sql> [justification] [--format table|csv|ndjson] [--at VERSION]"],
        example: "local 'SELECT name FROM Customer LIMIT 10'",
    },
    Command {
        group: "Read and change records",
        name: "act",
        summary: "Record a validated correction without changing the source.",
        forms: &["<purpose> <Action> <key> <params-json> <reason>", "<purpose> --batch <steps-json> <reason> [--preview]"],
        example: "local CorrectPrice 1 '{\"price\":125000}' 'Verified price'",
    },
    Command {
        group: "Read and change records",
        name: "history",
        summary: "Inspect local or tenant-scoped edit history.",
        forms: &["<dataset> <tenant> <Object> <key>", "<Object> <key>"],
        example: "Customer 001",
    },
    Command {
        group: "Read and change records",
        name: "snapshot",
        summary: "Capture data or list recorded versions.",
        forms: &["<create|list>"],
        example: "list",
    },
    Command {
        group: "Read and change records",
        name: "changes",
        summary: "Compare one record across versions.",
        forms: &["<purpose> <Object> <key> --from VERSION --to VERSION [--impact]"],
        example: "local Customer 001 --from 1 --to 2",
    },
    Command {
        group: "Read and change records",
        name: "events",
        summary: "Read the private operator event feed.",
        forms: &["[--after CURSOR] [--follow]"],
        example: "",
    },
    Command {
        group: "Check sources",
        name: "build",
        summary: "Publish derived SQL to local Parquet, S3 or database tables.",
        forms: &["<Object>|--all [--plan|--check|--full|--verify]", "--plan"],
        example: "StreetStats",
    },
    Command {
        group: "Check sources",
        name: "refresh",
        summary: "Publish one tenant-month of a PostgreSQL aggregate.",
        forms: &["<object> --tenant <tenant> --month YYYY-MM [--full]"],
        example: "daily --tenant north --month 2026-11",
    },
    Command {
        group: "Check sources",
        name: "status",
        summary: "Show saved checks, refresh or approve a quality baseline.",
        forms: &[
            "[--refresh] [--json] [--check]",
            "--promote OBJECT --observation ID [--json]",
        ],
        example: "--json",
    },
    Command {
        group: "Check sources",
        name: "discover",
        summary: "Suggest relationships from current data.",
        forms: &["--links [purpose]"],
        example: "--links local",
    },
    Command {
        group: "Check sources",
        name: "drift",
        summary: "Check schema changes or save a baseline.",
        forms: &[
            "[--from FILE] [--check] [--json]",
            "--baseline FILE",
            "--from FILE --review",
        ],
        example: "--from previous.json",
    },
    Command {
        group: "Check sources",
        name: "conflicts",
        summary: "Review upstream changes under local corrections.",
        forms: &["<purpose> [<Object> <key>]"],
        example: "local",
    },
    Command {
        group: "Check sources",
        name: "reconcile",
        summary: "Match identities across sources and review decisions.",
        forms: &["<purpose> <view> [--json] [--check | --review | --preview-json | --confirm-json | --history ID | --history-pair ANCHOR SOURCE KEY]"],
        example: "steward Customer --check",
    },
    Command {
        group: "Connect and operate",
        name: "serve",
        summary: "Start shared HTTP or use --local for Explorer and MCP.",
        forms: &["[--local [purpose]]"],
        example: "--local local",
    },
    Command {
        group: "Connect and operate",
        name: "mcp",
        summary: "Serve one purpose over stdio.",
        forms: &["<purpose>"],
        example: "local",
    },
    Command {
        group: "Connect and operate",
        name: "approvals",
        summary: "Inspect or decide shared action requests.",
        forms: &[
            "<list|unsettled>",
            "<show|approve|reject|reconcile|cancel> <approval-id>",
        ],
        example: "list",
    },
    Command {
        group: "Connect and operate",
        name: "projection",
        summary: "Verify or rebuild current corrections from edit history.",
        forms: &["<check|rebuild>", "check --all-tenants", "<check|rebuild> <dataset> <tenant>"],
        example: "check",
    },
    Command {
        group: "Connect and operate",
        name: "runs",
        summary: "Inspect activity journals for a local purpose or shared operator scope.",
        forms: &[
            "--purpose PURPOSE list",
            "--purpose PURPOSE show|events ID",
            "--purpose PURPOSE export ID --format json",
            "DATASET TENANT ACTOR CLIENT PURPOSE list|show ID|events ID|export ID --format json",
        ],
        example: "--purpose listing-maintenance list",
    },
    Command {
        group: "Connect and operate",
        name: "audit",
        summary: "Inspect local identifier reads, or a shared decision or receipt.",
        forms: &["", "<dataset> <tenant> <request-id-or-receipt-or-approval-id>"],
        example: "sales north request-1",
    },
    Command {
        group: "Connect and operate",
        name: "inspect",
        summary: "Export a tenant inspection to a file.",
        forms: &["<dataset> <tenant> --output FILE"],
        example: "sales north --output review.html",
    },
];

pub fn show(args: &[&str]) -> super::Result<bool> {
    if args == ["--version"] {
        println!("onto {}", env!("CARGO_PKG_VERSION"));
        return Ok(true);
    }
    if matches!(args, [] | ["-h" | "--help"]) {
        println!(
            "Try onto demo, set up files with onto init --guided ./data, or script discovery with onto init ./data."
        );
        println!("Run onto <command> --help for examples or onto --version for the version.");
        let mut group = "";
        for cmd in COMMANDS {
            if group != cmd.group {
                group = cmd.group;
                println!("\n{group}");
            }
            println!("  {:12} {}", cmd.name, cmd.summary);
        }
        return Ok(true);
    }
    let cmd = COMMANDS
        .iter()
        .find(|c| c.name == args[0])
        .ok_or("unknown command, see onto --help")?;
    if !matches!(args, [_, "-h" | "--help"]) {
        return Ok(false);
    }
    println!("{}\n", cmd.summary);
    for form in cmd.forms {
        println!("  onto {} {form}", cmd.name);
    }
    println!("\nExample\n  onto {} {}", cmd.name, cmd.example);
    if cmd.name == "status" {
        println!("Local freshness measures the newest update anywhere in the source. It does not guarantee every row is current. Shared aggregate status reads publication metadata only.");
    }
    if cmd.name == "init" {
        println!(
            "Scripted file discovery starts with no grants. Retry a partial import with onto init --draft retry ./data Customer=id. Guided setup asks before saving or starting Explorer."
        );
        println!("Worksheets can also open a temporary preview without saving. Use an empty project directory.");
    }
    Ok(true)
}
