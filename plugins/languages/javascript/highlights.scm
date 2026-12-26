; A later rule wins over an earlier one for the same part of the text, and an inner part wins over
; the part around it. The plugins for JavaScript, TypeScript and HTML have the same copy of this file.

; Types

((identifier) @type
 (#match? @type "^_*[A-Z]"))

; Names in capitals are constants. One letter alone is more often a type.
([
  (identifier)
  (property_identifier)
  (shorthand_property_identifier)
  (shorthand_property_identifier_pattern)
] @constant
 (#match? @constant "^_*[A-Z][A-Z0-9_]+$"))
(new_expression
  constructor: (identifier) @type)

; Functions

(function_declaration
  name: (identifier) @function)
(function_expression
  name: (identifier) @function)
(generator_function_declaration
  name: (identifier) @function)
(generator_function
  name: (identifier) @function)
(method_definition
  name: [(property_identifier) (private_property_identifier)] @function.method)
(variable_declarator
  name: (identifier) @function
  value: [(arrow_function) (function_expression)])
(assignment_expression
  left: (identifier) @function
  right: [(arrow_function) (function_expression)])
(assignment_expression
  left: (member_expression
    property: (property_identifier) @function.method)
  right: [(arrow_function) (function_expression)])
(pair
  key: (property_identifier) @function.method
  value: [(arrow_function) (function_expression)])
(call_expression
  function: (identifier) @function)
(call_expression
  function: (member_expression
    property: [(property_identifier) (private_property_identifier)] @function.method))

; Decorators

(decorator
  "@" @attribute)
(decorator
  (identifier) @attribute)
(decorator
  (member_expression
    property: (property_identifier) @attribute) @attribute)
(decorator
  (call_expression
    function: (identifier) @attribute))
(decorator
  (call_expression
    function: (member_expression
      property: (property_identifier) @attribute) @attribute))

(statement_identifier) @label

; Literals. The code in a template string is not a part of its text.

(string) @string
(template_string
  "`" @string)
(template_string
  (string_fragment) @string)
(escape_sequence) @escape
(regex) @string.special
(number) @number
(true) @constant.builtin
(false) @constant.builtin
(null) @constant.builtin
(undefined) @constant.builtin

(comment) @comment
(html_comment) @comment
(hash_bang_line) @comment

(this) @keyword
(super) @keyword
[
  "as"
  "async"
  "await"
  "break"
  "case"
  "catch"
  "class"
  "const"
  "continue"
  "debugger"
  "default"
  "delete"
  "do"
  "else"
  "export"
  "extends"
  "finally"
  "for"
  "from"
  "function"
  "get"
  "if"
  "import"
  "in"
  "instanceof"
  "let"
  "new"
  "of"
  "return"
  "set"
  "static"
  "switch"
  "throw"
  "try"
  "typeof"
  "var"
  "void"
  "while"
  "with"
  "yield"
] @keyword
