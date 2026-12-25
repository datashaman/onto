"""Stage public Markdown only, keeping repository links valid in the manual."""
import os
import re
import shutil
import subprocess
from pathlib import Path

manual = Path("target/manual")
pages = Path("target/pages")
for directory in (manual, pages):
    if directory.exists():
        shutil.rmtree(directory)
shutil.copytree("website", pages)
manual.mkdir(parents=True)
for asset in ("website/mark.svg", "website/brand.css", "docs-theme/docs.css"):
    shutil.copy(asset, manual)

sources = [Path("README.md"), Path("deploy/README.md"), Path("examples/README.md"),
           *Path("examples").glob("*/README.md"), *Path("docs").rglob("*.md")]
routes = {src: src.relative_to("docs") if src.parts[0] == "docs" else src for src in sources}


def rewrite(match):
    path = match[1]
    fragment = (match[2] or "").replace("--", "-")
    target = Path(os.path.normpath(src.parent / path))
    if target in routes:
        url = os.path.relpath(routes[target], dest.parent)
    else:
        url = f"https://github.com/datashaman/onto/blob/main/{target}"
    return f"]({url}{fragment})"


for src, dest in routes.items():
    output = manual / dest
    output.parent.mkdir(parents=True, exist_ok=True)
    content = re.sub(r"\]\(([^:#)\s]+)(#[^)]*)?\)", rewrite, src.read_text())
    if src == Path("README.md"):
        content = content.replace("# Onto\n\n[Onto website](https://datashaman.github.io/onto/)", "# Get started", 1)
    output.write_text(content)

subprocess.run(["mkdocs", "build"], check=True)


for link in re.findall(r'href="(docs/[^"]*)"', (pages / "index.html").read_text()):
    route, _, anchor = link.partition("#")
    page = pages / route / "index.html"
    assert page.is_file(), f"Missing documentation page: {link}"
    assert not anchor or f'id="{anchor}"' in page.read_text(), f"Missing section: {link}"
