; A later rule wins over an earlier one for the same part of the text, and an inner part wins over
; the part around it.

(pair
  [
    (bare_key)
    (quoted_key)
    (dotted_key)
  ] @type)

; A name without a value, or beside another fault. The rest of the file keeps its rules.
(ERROR
  [
    (bare_key)
    (quoted_key)
    (dotted_key)
  ] @type)

; The names of tables

(table
  [
    (bare_key)
    (quoted_key)
    (dotted_key)
  ] @keyword)
(table_array_element
  [
    (bare_key)
    (quoted_key)
    (dotted_key)
  ] @keyword)

(ERROR
  "["
  .
  [
    (bare_key)
    (quoted_key)
    (dotted_key)
  ] @keyword)

(string) @string
(escape_sequence) @escape
(integer) @number
(float) @number
(boolean) @constant.builtin
(offset_date_time) @constant
(local_date_time) @constant
(local_date) @constant
(local_time) @constant

(comment) @comment
