(lambda ast, names, path, code: (
    ast.increment_lineno(code, {line}),
    exec(compile(ast.Module(code.body[:-1], []), path, "exec"), names),
    exec(compile(ast.Interactive(code.body[-1:]), path, "single"), names),
))(__import__("ast"), globals(), {path}, __import__("ast").parse({text}))
