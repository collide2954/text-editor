; A later rule wins over an earlier one for the same part of the text, and an inner part wins over
; the part around it.

; Functions

(function_definition
  name: (identifier) @function)
(call
  function: (identifier) @function)
(call
  function: (attribute
    attribute: (identifier) @function.method))

; Types

((identifier) @type
 (#match? @type "^_*[A-Z]"))
(class_definition
  name: (identifier) @type)
(type
  (identifier) @type)
(type
  (attribute
    attribute: (identifier) @type))
(type
  (binary_operator
    (identifier) @type))
(type
  (binary_operator
    (binary_operator
      (identifier) @type)))
(generic_type
  (identifier) @type)

; Names in capitals are constants. One letter alone is more often a type.
((identifier) @constant
 (#match? @constant "^_*[A-Z][A-Z0-9_]+$"))

; Decorators

(decorator
  "@" @attribute)
(decorator
  (identifier) @attribute)
(decorator
  (attribute
    attribute: (identifier) @attribute) @attribute)
(decorator
  (call
    function: (identifier) @attribute))
(decorator
  (call
    function: (attribute
      attribute: (identifier) @attribute) @attribute))

; Literals. The code in an f-string is not a part of its text.

(string_start) @string
(string_content) @string
(string_end) @string
(format_specifier) @string
(type_conversion) @string
(escape_sequence) @escape
(escape_interpolation) @escape

(integer) @number
(float) @number
(true) @constant.builtin
(false) @constant.builtin
(none) @constant.builtin
(ellipsis) @constant.builtin

(comment) @comment

[
  "and"
  "as"
  "assert"
  "async"
  "await"
  "break"
  "case"
  "class"
  "continue"
  "def"
  "del"
  "elif"
  "else"
  "except"
  "finally"
  "for"
  "from"
  "global"
  "if"
  "import"
  "in"
  "is"
  "is not"
  "lambda"
  "match"
  "nonlocal"
  "not"
  "not in"
  "or"
  "pass"
  "raise"
  "return"
  "try"
  "type"
  "while"
  "with"
  "yield"
] @keyword
