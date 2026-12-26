; A later rule wins over an earlier one for the same part of the text, and an inner part wins over
; the part around it.

; Selectors

(tag_name) @tag
(universal_selector) @tag
(nesting_selector) @tag
(class_selector
  (class_name) @type)
(id_selector
  (id_name) @type)
(pseudo_class_selector
  (class_name) @attribute)
(pseudo_element_selector
  (tag_name) @attribute)
(attribute_name) @attribute
(keyframes_name) @function

; Values

(function_name) @function
(string_value) @string
(attribute_selector
  (plain_value) @string)
(color_value) @constant
(integer_value) @number
(float_value) @number
(unit) @number

(comment) @comment

[
  "@charset"
  "@import"
  "@keyframes"
  "@media"
  "@namespace"
  "@supports"
  "and"
  "not"
  "only"
  "or"
] @keyword
(at_keyword) @keyword
(from) @keyword
(to) @keyword
(important) @keyword
