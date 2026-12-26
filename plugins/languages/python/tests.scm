; The functions and classes that pytest collects with its default settings. The range of a test
; includes its decorators.

(module
  [
    (function_definition
      name: (identifier) @name)
    (decorated_definition
      definition: (function_definition
        name: (identifier) @name))
  ] @test
  (#match? @name "^test"))

; A test class has the prefix `Test`, or the base class `TestCase` of `unittest`.
(module
  [
    (class_definition
      name: (identifier) @name)
    (decorated_definition
      definition: (class_definition
        name: (identifier) @name))
  ] @test
  (#match? @name "^Test"))
(module
  [
    (class_definition
      name: (identifier) @name
      superclasses: (argument_list) @bases)
    (decorated_definition
      definition: (class_definition
        name: (identifier) @name
        superclasses: (argument_list) @bases))
  ] @test
  (#match? @bases "TestCase"))

(class_definition
  name: (identifier) @class
  body: (block
    [
      (function_definition
        name: (identifier) @name)
      (decorated_definition
        definition: (function_definition
          name: (identifier) @name))
      (class_definition
        name: (identifier) @name)
    ] @test)
  (#match? @class "^Test")
  (#match? @name "^(test|Test)"))
(class_definition
  superclasses: (argument_list) @bases
  body: (block
    [
      (function_definition
        name: (identifier) @name)
      (decorated_definition
        definition: (function_definition
          name: (identifier) @name))
    ] @test)
  (#match? @bases "TestCase")
  (#match? @name "^test"))
