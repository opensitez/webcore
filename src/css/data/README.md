# Quotation Delimiters

`cldr_quotes.json` is generated from Unicode CLDR's `cldr-misc-full` npm package,
version 48.2.0. The source archive is:

https://registry.npmjs.org/cldr-misc-full/-/cldr-misc-full-48.2.0.tgz

Run `node scripts/generate_quote_data.mjs PATH_TO_ARCHIVE` from webcore to
regenerate the compact data and its accompanying `UNICODE-LICENSE.txt` notice.
The generator validates the package name/version and reads structured delimiter
JSON. It does not fetch anything or run during page loading.

The asset contains locale-to-system indexes and deduplicated outer/inner quote
pairs. Runtime lookup uses a once-initialized shared table, case-insensitive
language tags, subtag fallback, and English for missing/unknown languages.
`language_aliases.json` contains IANA preferred values for language,
grandfathered and redundant language-tag records. Its registry date is retained
in the generated file. Download the IANA Language Subtag Registry from
https://www.iana.org/assignments/language-subtag-registry/language-subtag-registry
and run `node scripts/generate_language_alias_data.mjs PATH_TO_REGISTRY` to
regenerate it. The generator reads registry records and validates/sorts aliases;
neither generator fetches data during page loading. This registry-derived table
is separate from the Unicode-licensed CLDR delimiter data.

Runtime quotation lookup follows preferred language values before locale
fallback, preserving trailing subtags. If CLDR has no preferred-code locale,
the original tag's macrolanguage fallback remains available. This is not a
general Intl locale canonicalizer: script/territory/variant aliases, likely
subtags and extlang minimization are not implemented here. Explicit CSS
quote pairs and `quotes:none` bypass locale selection; computed `quotes:auto`
remains `auto` rather than becoming an explicit inherited string list.
