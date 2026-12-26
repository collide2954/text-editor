"""Reads the variables of a kernel for the editor.

The editor runs this module in its own namespace, so its names are not visible to the code of the
user.
"""

import datetime
import json
import os
import reprlib
import sys
import types

# Maximum number of characters of a value.
LONGEST = 200
# Maximum number of columns of a table.
WIDEST = 200
# Maximum number of variables in the list.
MOST = 2000
# About how many bytes the editor needs for a cell of a table in addition to its text.
CELL = 24


class Answer:
    """A value that the kernel sends as JSON."""

    def __init__(self, content):
        self.content = content

    def __repr__(self):
        return "Answer"

    def _repr_mimebundle_(self, include=None, exclude=None):
        return {"application/json": self.content}


def answer(space, question, *words):
    try:
        return Answer({"ok": QUESTIONS[question](space, *words)})
    except Exception as error:
        return Answer({"error": f"{type(error).__name__}: {error}"})


def is_a(value, module, *names):
    """Whether a value has a class of a library. This does not import the library."""
    module = sys.modules.get(module)
    kinds = tuple(kind for name in names if (kind := getattr(module, name, None)))
    return isinstance(value, kinds)


def is_table(value):
    if is_a(value, "pandas", "DataFrame", "Series") or is_a(value, "polars", "DataFrame", "Series"):
        return True
    return is_a(value, "numpy", "ndarray") and value.ndim in (1, 2)


SHORT = reprlib.Repr()
SHORT.maxstring = SHORT.maxother = SHORT.maxlong = LONGEST
SHORT.maxlist = SHORT.maxtuple = SHORT.maxset = SHORT.maxfrozenset = SHORT.maxdict = 20
SHORT.maxlevel = 3

# The classes of values that are not data.
CODE = (types.ModuleType, types.FunctionType, types.BuiltinFunctionType, type)
# The classes that contain other values.
GROUPS = (list, tuple, set, frozenset, dict)
# The classes whose text is short and has no side effects.
SIMPLE = (bool, int, float, complex, str, bytes, bytearray, range, slice, type(None), os.PathLike)
SIMPLE += (datetime.date, datetime.time, datetime.timedelta, *GROUPS)


def size(value):
    shape = getattr(value, "shape", None)
    if isinstance(shape, tuple) and shape and all(isinstance(side, int) for side in shape):
        return " \u00d7 ".join(f"{side:,}" for side in shape)
    if isinstance(value, (str, bytes, bytearray, list, tuple, set, frozenset, dict)):
        return f"{len(value):,}"
    return ""


def content(value):
    if is_a(value, "pandas", "DataFrame") or is_a(value, "polars", "DataFrame"):
        names = [str(name) for name in value.columns[:20]]
        return cut(", ".join(names))
    if is_a(value, "pandas", "Series") or is_a(value, "numpy", "ndarray"):
        return cut(str(value.dtype))
    if is_a(value, "polars", "Series"):
        return cut(str(value.dtype))
    is_scalar = is_a(value, "numpy", "generic") or is_a(value, "pandas", "Timestamp")
    if is_scalar or isinstance(value, SIMPLE):
        return cut(SHORT.repr(value))
    return ""


def cut(text, most=LONGEST):
    # The rest of a long text only costs time.
    start = text[: 10 * most]
    # A message cannot contain half of a surrogate pair.
    short = " ".join(start.encode("utf-8", "replace").decode("utf-8").split())
    if len(short) <= most and len(start) == len(text):
        return short
    return short[: most - 1] + "\u2026"


def variables(space):
    """Returns the first variables, and the number of the others."""
    shell = sys.modules["IPython"].get_ipython()
    hidden = getattr(shell, "user_ns_hidden", {})
    found, others = [], 0
    for name, value in list(space.items()):
        if name.startswith("_") or name in hidden and value is hidden[name]:
            continue
        if isinstance(value, CODE):
            continue
        if len(found) == MOST:
            others += 1
            continue
        try:
            about = [cut(size(value)), content(value)]
        except Exception:
            about = ["", ""]
        # The editor finds a table by its whole name.
        has_rows = is_table(value) and name == cut(name)
        found.append([cut(name), cut(type(value).__name__), *about, has_rows])
    return {"variables": found, "others": others}


def text(value, most):
    if isinstance(value, float):
        return repr(value)
    if isinstance(value, (bytes, bytearray)):
        value = value[:most]
    try:
        return cut(SHORT.repr(value) if isinstance(value, GROUPS) else str(value), most)
    except Exception:
        return f"<{cut(type(value).__name__, most)}>"


def table(space, name, first, count, width, most):
    """Returns some rows of a table, with the types of the columns in the second row of the head.

    Each text has at most `width` characters. After about `most` bytes, the other rows are left out.
    """
    value = space[name]
    if not is_table(value):
        raise TypeError(f"{name} is not a table")
    if is_a(value, "pandas", "Series"):
        value = value.to_frame(value.name if value.name is not None else name)
    if is_a(value, "polars", "Series"):
        value = value.to_frame(value.name or name)
    rows = value.shape[0]
    last = min(first + count, rows)
    if is_a(value, "pandas", "DataFrame"):
        columns = value.shape[1]
        value = value.iloc[first:last, :WIDEST]
        index = value.index
        heads = [[str(label) if label is not None else "" for label in index.names]]
        heads.append([""] * index.nlevels)
        for place, label in enumerate(value.columns):
            heads[0].append("/".join(map(str, label)) if isinstance(label, tuple) else str(label))
            heads[1].append(str(value.dtypes.iloc[place]))
        labels = [list(label) if index.nlevels > 1 else [label] for label in index]
        values = [value.iloc[:, place].tolist() for place in range(value.shape[1])]
        values = zip(*values) if values else [()] * len(labels)
        body = ([*label, *row] for label, row in zip(labels, values))
        sides = index.nlevels
    elif is_a(value, "polars", "DataFrame"):
        columns = value.shape[1]
        value = value[first:last, :WIDEST]
        heads = [["", *value.columns], ["", *map(str, value.dtypes)]]
        body = ([first + place, *row] for place, row in enumerate(value.iter_rows()))
        sides = 1
    else:
        columns = value.shape[1] if value.ndim == 2 else 1
        part = value[first:last, :WIDEST] if value.ndim == 2 else value[first:last, None]
        heads = [["", *map(str, range(part.shape[1]))], ["", *[str(value.dtype)] * part.shape[1]]]
        body = ([first + place, *row] for place, row in enumerate(part.tolist()))
        sides = 1
    heads = [[cut(word, width) for word in row] for row in heads]
    lines, used = [], 0
    for row in body:
        lines.append([text(value, width) for value in row])
        used += sum(CELL + len(word.encode()) for word in lines[-1])
        if used >= most:
            break
    note = f"{columns:,} columns, the first {WIDEST} are shown" if columns > WIDEST else ""
    return {"heads": heads, "rows": lines, "labels": sides, "count": rows, "note": note}


def plot(space, kind, data):
    """Returns the page of a plot for the browser."""
    if kind == "plotly":
        import plotly.io

        figure = plotly.io.from_json(data, skip_invalid=True)
        return figure.to_html(include_plotlyjs=True)
    import altair

    return altair.Chart.from_json(data, validate=False).to_html()


QUESTIONS = {"variables": variables, "table": table, "plot": plot}
