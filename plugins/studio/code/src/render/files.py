"""Handles the files of a render for the editor, in the folder of the document.

The first argument is the task, and the second one is the document or its page.
"""

import html.parser
import json
import os
import re
import sys

# The formats of pictures, which the editor does not compare. The editor needs some data for each.
PICTURES = ("image/png", "image/jpeg")
# The attribute with the file that an element shows or runs.
FILES = dict.fromkeys(["audio", "embed", "iframe", "img", "script", "source", "video"], "src")
FILES.update(link="href", object="data")
MEGABYTE = 1024 * 1024


def settings(document):
    """Returns the files with settings for a document.

    They are in its folder and in the folders above it, up to the one of its project.
    """
    folder = os.path.dirname(os.path.abspath(document))
    while True:
        try:
            names = os.listdir(folder)
        except OSError:
            names = []
        found = [name for name in names if name in ("_metadata.yml", "_metadata.yaml")]
        is_project = "_quarto.yml" in names or "_quarto.yaml" in names
        if is_project:
            # A project can have a file for each of its profiles, such as `_quarto-web.yml`.
            found += [name for name in names if name.startswith("_quarto")]
        yield from (os.path.join(folder, name) for name in found)
        above = os.path.dirname(folder)
        if is_project or above == folder:
            return
        folder = above


def can_keep(path):
    """Whether some settings can ask Quarto to keep the notebook.

    This does not read all of YAML, and prefers to keep a file.
    """
    if not os.path.isfile(path):
        return False
    with open(path, encoding="utf-8", errors="replace") as file:
        for line in file:
            if line.lstrip().startswith("#"):
                continue
            # These files can contain any setting.
            if line.startswith("metadata-files"):
                return True
            value = re.search(r"""keep-ipynb["' ]*:\s*(\w*)""", line)
            if value and value[1].lower() != "false":
                return True
    return False


def notebooks(document):
    """Returns the possible paths of the notebook. The name depends on the version of Quarto."""
    start = os.path.splitext(document)[0]
    return [start + ".quarto_ipynb", start + ".ipynb"]


def prepare(document):
    """Prints the path of Python, and who has asked for the notebook of the document."""
    if any(map(can_keep, [document, *settings(document)])):
        notebook = "kept"
    elif any(map(os.path.exists, notebooks(document))):
        # Another file has its name.
        notebook = "unknown"
    else:
        notebook = "added"
    print(json.dumps({"python": sys.executable, "notebook": notebook}))


def finish(document, notebook):
    """Prints the outputs of the cells, and removes a notebook that the editor has added."""
    paths = [path for path in notebooks(document) if os.path.isfile(path)]
    if notebook == "unknown" or not paths:
        return
    try:
        with open(paths[0], encoding="utf-8") as file:
            cells = json.load(file)["cells"]
    finally:
        if notebook == "added":
            os.remove(paths[0])
    cells = [cell for cell in cells if cell["cell_type"] == "code"]
    for output in (output for cell in cells for output in cell["outputs"]):
        data = output.get("data", {})
        data.update((name, "AAAA") for name in PICTURES if name in data)
    outputs = [{"cell_type": "code", "outputs": cell["outputs"]} for cell in cells]
    print(json.dumps({"cells": outputs}))


class Page(html.parser.HTMLParser):
    """Looks for files that a page needs."""

    is_whole = True

    def handle_starttag(self, tag, attributes):
        path = dict(attributes).get(FILES.get(tag))
        # An address with a scheme can also contain the data itself.
        if path and not re.match("#|//|[a-z][a-z0-9+.-]*:", path.strip(), re.IGNORECASE):
            self.is_whole = False


def show(path, most):
    """Prints a page for the browser, which gets it without the files beside it."""
    name = os.path.basename(path)
    kind = os.path.splitext(path)[1].lower()
    if kind not in (".html", ".pdf"):
        sys.exit(f"The editor opens only HTML pages and PDF files, and not {name}")
    size = os.path.getsize(path)
    if size > int(most):
        most = int(most) // MEGABYTE
        size = -(-size // MEGABYTE)
        sys.exit(f"The browser gets pages of up to {most} MiB, and {name} has {size} MiB")
    with open(path, "rb") as file:
        content = file.read()
    if kind == ".html":
        page = Page()
        page.feed(content.decode("utf-8", "replace"))
        if not page.is_whole:
            sys.exit(
                f"{name} needs the files beside it. It opens here only with embed-resources: true "
                "in the document"
            )
    sys.stdout.buffer.write(content)


TASKS = {"prepare": prepare, "finish": finish, "show": show}
task, *words = sys.argv[1:]
TASKS[task](*words)
