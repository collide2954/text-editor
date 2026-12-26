"""Finds the command that adds a package to the environment of a project, without a change.

The arguments are the package, the folder of the file, the folder of the project, and the folder of
the environment that the editor uses, which is empty without one.
"""

import json
import os
import sys


def has_table(file, start):
    try:
        with open(file, encoding="utf-8", errors="replace") as lines:
            return any(line.startswith(start) for line in lines)
    except OSError:
        return False


def is_inside(path, folder):
    pairs = (path, folder), (os.path.realpath(path), os.path.realpath(folder))
    return any((own + os.sep).startswith(os.path.join(top, "")) for own, top in pairs)


def find(package, folder, project, environment):
    top = folder
    while is_inside(top, project):
        has = lambda name: os.path.isfile(os.path.join(top, name))
        # The user can select an environment that does not belong to the project.
        if not environment or is_inside(environment, top):
            is_pixi = has("pixi.toml") or has("pixi.lock")
            if is_pixi or has_table(os.path.join(top, "pyproject.toml"), "[tool.pixi"):
                return ["pixi", "add", package], top
            if has("uv.lock"):
                return ["uv", "add", "--dev", package], top
            if has("poetry.lock"):
                return ["poetry", "add", "--group", "dev", package], top
        if os.path.exists(os.path.join(top, ".git")) or os.path.dirname(top) == top:
            break
        top = os.path.dirname(top)

    # An environment without Python uses the one of the system, which must stay as it is.
    if not environment or os.path.realpath(sys.prefix) != os.path.realpath(environment):
        return None
    # An environment of uv does not contain pip.
    if has_table(os.path.join(environment, "pyvenv.cfg"), "uv ="):
        is_own = is_inside(environment, project)
        own = os.path.relpath(environment, folder) if is_own else environment
        return ["uv", "pip", "install", "--python", own, package], folder
    return ["python", "-m", "pip", "install", package], folder


print(json.dumps(find(*sys.argv[1:])))
