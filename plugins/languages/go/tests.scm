; The functions that `go test` runs. A small letter after the first word makes a name a plain one.
((function_declaration
  name: (identifier) @name) @test
  (#match? @name "^(Test|Example|Fuzz)([^\\p{Ll}]|$)")
  (#not-eq? @name "TestMain"))
