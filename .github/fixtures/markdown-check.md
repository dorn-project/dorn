---
title: A title in frontmatter
description: "[not a body link](missing.md)"
---

# [Visible **title**](https://example.test/title "Ignored title")

## [Reference heading][ref]

Setext with _markup_
====================

Setext lower level
------------------

## Repeat
## Repeat
## Repeat-1
## Repeat
## Inline `code_name` <em>text</em> &amp; punctuation

[x](https://example.test/path "Double quoted title")
[x](https://example.test/single 'Single quoted title')
[x](https://example.test/parenthetic (Parenthetic title))
[x](<https://example.test/path with spaces> "Angle brackets")
[x](https://example.test/with_(balanced_(parentheses)))
[x](https://example.test/escaped\(paren\))
[ref]: <https://example.test/reference path> 'Reference title'
[bare]: https://example.test/reference_(balanced)
[local]: /README.md
[![Badge](https://example.test/badge.svg)](/README.md)

`[not a link](fake-inline.md)` and `` `[also not a link](fake-inline-2.md)` ``.

```markdown
# Not a heading
Tilde code is not a fence closer:
~~~
[not a link](fake-fence.md)
````

~~~markdown
# Also not a heading
[not a link](fake-tilde-fence.md)
~~~
