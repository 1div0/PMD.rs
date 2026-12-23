# The built-in fonts

The five fonts in this folder are Noto Serif and Noto Sans Mono, cut down to Latin text. A compiled file embeds those that its text needs, and has all of their characters.

The fonts in `whole` are for the characters that these five lack. They are the files that their makers publish, not changed. A compiled file embeds a small font with the characters that it uses, and none of these files as it is.

| File | Version | For |
|:--|:--|:--|
| `NotoSerif-Regular.ttf`, `-Italic`, `-Bold`, `-BoldItalic` | 2.015 | More Latin letters, Greek and Cyrillic, in the four faces of the text |
| `NotoSansMono-Regular.ttf` | 2.015 | The same in code, arrows and box drawings |
| `NotoSansMath-Regular.ttf` | 3.000 | Mathematics and arrows |
| `NotoSansSymbols2-Regular.ttf` | 2.008 | Symbols |
| `NotoSansSymbols-Regular.ttf` | 2.003 | Symbols |
| `NotoEmoji-Regular.ttf` | 3.006 | Emoji, drawn in one colour |

- **Where they come from:** all but the last from the folders `fonts/<name>/unhinted/ttf` of <https://github.com/notofonts/notofonts.github.io>, at commit `fbe71b8489db71939ab646f91dd3fb6e8d9cdc82`. The last is what Google Fonts gives for Noto Emoji at weight 400.
- **To check them:** `shasum -a 256 -c SHA256SUMS` in `whole`.
- **Licence:** the SIL Open Font License, Version 1.1, in `OFL.txt` with the notice of each font.
