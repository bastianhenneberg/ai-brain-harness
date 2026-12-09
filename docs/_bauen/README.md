# How these docs are built

```bash
python3 bauen.py ../ ../markdown
```

Layout in `stil.py`, diagrams in `svg.py`, text in `inhalt*.py`. HTML and
Markdown come from the same source — otherwise they drift apart, and the
Markdown version is the one nobody keeps up to date.
