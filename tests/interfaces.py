"""Check the manual against the CLI and shared Explorer gateway."""
import ast
import re
import subprocess
import sys
from pathlib import Path


def check(label, actual, documented):
    missing = actual - documented
    stale = documented - actual
    if not actual or missing or stale:
        sys.exit(f"Update docs/interfaces.md for {label}: missing {sorted(missing)}, stale {sorted(stale)}")


guide = Path("docs/interfaces.md").read_text()
help_text = subprocess.check_output([sys.argv[1], "--help"], text=True)
columns = [row.split("|")[2] for row in guide.splitlines() if row.startswith("|")]
check("CLI", set(re.findall(r"^  ([\w-]+)  +", help_text, re.M)),
      set(re.findall(r"`([\w-]+)`", " ".join(columns))))

gateway = Path("deploy/explorer/server.mjs").read_text()
allowlist = re.search(r"const tools = new Set\((\[.*?\])\)", gateway, re.S)
if not allowlist:
    sys.exit("Cannot find shared Explorer tool allowlist")
tools = next((row for row in guide.splitlines() if row.startswith("Browser tools:")), "")
check("browser tools", set(ast.literal_eval(allowlist[1])), set(re.findall(r"`([\w-]+)`", tools)))

projects = ast.parse(Path("deploy/explorer/projects.py").read_text())
names = next(ast.literal_eval(node.value) for node in projects.body
             if isinstance(node, ast.Assign) and getattr(node.targets[0], "id", "") == "READ_TOOLS")
project_tools = next((row for row in guide.splitlines() if row.startswith("Project MCP tools:")), "")
check("project MCP tools", set(names), set(re.findall(r"`([\w-]+)`", project_tools)))
