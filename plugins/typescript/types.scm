; The types of TypeScript, in addition to the rules for JavaScript

(type_identifier) @type
(predefined_type) @type.builtin
(enum_declaration
  name: (identifier) @type)

(function_signature
  name: (identifier) @function)
(method_signature
  name: (property_identifier) @function.method)
(abstract_method_signature
  name: (property_identifier) @function.method)
(public_field_definition
  name: (property_identifier) @function.method
  value: [(arrow_function) (function_expression)])

(template_literal_type
  "`" @string)
(template_literal_type
  (string_fragment) @string)

[
  "abstract"
  "accessor"
  "asserts"
  "declare"
  "enum"
  "global"
  "implements"
  "infer"
  "interface"
  "is"
  "keyof"
  "module"
  "namespace"
  "override"
  "private"
  "protected"
  "public"
  "readonly"
  "satisfies"
  "type"
] @keyword
