# Bundled vocabulary

Word lists that vt-lint adds to harper's curated English dictionary, so that ordinary scientific
writing is not flagged. They were written for VellTeX and are covered by the project's MIT license.

* `science.txt`: technical and academic vocabulary (physics, optics, quantum science, mathematics,
  computing, engineering, chemistry, materials, biology, medicine) and common academic words that the
  curated dictionary lacks.
* `names.txt`: names of scientists and mathematicians that appear in the names of effects, equations
  and methods, and the adjectives formed from them (`Markovian`, `Hermitian`, ...).
* `abbreviations.txt`: abbreviations used in academic text (`Eq`, `Fig`, `Ref`, `cf`, ...) and units.

Format: words separated by whitespace; lines starting with `#` are comments. `word/s` adds the word and
its regular plural (`qubit/s` → `qubit`, `qubits`; `-s/-x/-z/-ch/-sh` → `-es`; consonant + `y` →
`-ies`). Write irregular forms out in full. Capitalization matters: a lowercase entry also accepts the
capitalized form at the start of a sentence, while a capitalized entry (a name) accepts only that form.

Plurals, `-ly` adverbs, common prefixes (`non`, `multi`, `nano`, ...), compounds of two nouns and
British/American spelling variants of known words are accepted by rules in `src/vocab.rs`, so they do
not need to be listed.
