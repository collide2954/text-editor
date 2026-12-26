; The elements of JSX. The plugins for JavaScript and TypeScript have the same copy of this file.

(jsx_opening_element
  name: (_) @tag)
(jsx_closing_element
  name: (_) @tag)
(jsx_self_closing_element
  name: (_) @tag)
; The parts of a name such as `Menu.Item`
(jsx_opening_element
  name: (member_expression
    object: (identifier) @tag))
(jsx_closing_element
  name: (member_expression
    object: (identifier) @tag))
(jsx_self_closing_element
  name: (member_expression
    object: (identifier) @tag))

(jsx_attribute
  (property_identifier) @attribute)
(html_character_reference) @escape
