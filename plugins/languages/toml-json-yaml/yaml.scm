; A later rule wins over an earlier one for the same part of the text, and an inner part wins over
; the part around it.

(string_scalar) @string
(double_quote_scalar) @string
(single_quote_scalar) @string
(block_scalar) @string
(block_scalar
  [
    "|"
    ">"
  ] @keyword)
(escape_sequence) @escape
(integer_scalar) @number
(float_scalar) @number
(boolean_scalar) @constant.builtin
(null_scalar) @constant.builtin
((string_scalar) @constant
 (#match? @constant "^[0-9]{4}-[0-9]{2}-[0-9]{2}([Tt ][0-9].*)?$"))

; Names. A name before a fault has no value, and the parser leaves it alone with its colon.

(_
  key: (flow_node
    [
      (double_quote_scalar)
      (single_quote_scalar)
      (plain_scalar)
    ] @type))
(_
  key: (flow_node
    (plain_scalar
      (_) @type)))
(ERROR
  (flow_node
    [
      (double_quote_scalar)
      (single_quote_scalar)
      (plain_scalar)
    ] @type)
  .
  ":")
(ERROR
  (flow_node
    (plain_scalar
      (_) @type))
  .
  ":")

(anchor) @function
(alias) @function
(tag) @keyword
[
  (yaml_directive)
  (tag_directive)
  (reserved_directive)
] @keyword

(comment) @comment
