; A later rule wins over an earlier one for the same part of the text, and an inner part wins over
; the part around it.

; Parts of a string have their own rule, so that one without its end also has colors.
(string) @string
(string_content) @string
(escape_sequence) @escape
(pair
  key: (string) @type)
(pair
  key: (string
    (string_content) @type))

(number) @number
(true) @constant.builtin
(false) @constant.builtin
(null) @constant.builtin

(comment) @comment
