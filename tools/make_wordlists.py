"""Build data/words_en.txt and data/words_fa.txt (frequent words, for automatic layout detection).

Needs `pip install wordfreq` (development only). Word data: wordfreq, CC BY-SA 4.0.
"""
import re
from pathlib import Path

from wordfreq import top_n_list

DATA = Path(__file__).resolve().parent.parent / "data"
SIZE = 50000
PATTERNS = {"en": re.compile(r"^[a-z]+$"), "fa": re.compile(r"^[؀-ۿ‌]+$")}

DATA.mkdir(exist_ok=True)
for lang, pattern in PATTERNS.items():
    # the app normalizes Arabic yeh/kaf when it loads the lists
    words = [w for w in top_n_list(lang, SIZE * 2) if pattern.match(w)][:SIZE]
    (DATA / f"words_{lang}.txt").write_text("\n".join(words) + "\n", encoding="utf-8")
    print(lang, len(words))
