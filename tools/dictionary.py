"""Regenerate the offline lexicon. Only the two pinned data archives are read."""
from functools import cache
import hashlib
import io
import json
from pathlib import Path
import re
import sys
import tarfile
import unicodedata
import zipfile

DATA = Path(__file__).resolve().parents[1] / "crates/graver-engine/data"


def archive(filename, digest):
    data = (Path(sys.argv[1]) / filename).read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Unexpected digest: {filename}")
    return io.BytesIO(data)


@cache
def syllable(value):
    text = unicodedata.normalize("NFD", value).replace("u\u0308", "v")
    return "".join(ch for ch in text if not unicodedata.combining(ch))


def generate():
    with zipfile.ZipFile(archive("pypinyin-0.56.0-py2.py3-none-any.whl",
                               "6b7d286e06e362ad8a099112e0b53ab0159fb9e6239940f50b27b2873eba24fa")) as src:
        chars = {chr(int(k)): list(dict.fromkeys(map(syllable, v.split(","))))
                 for k, v in json.loads(src.read("pypinyin/pinyin_dict.json")).items()}
        phrases = json.loads(src.read("pypinyin/phrases_dict.json"))
    with tarfile.open(fileobj=archive("jieba-0.42.1.tar.gz",
                                     "055ca12f62674fafed09427f176506079bc135638a14e23e25be909131928db2")) as src:
        words = {}
        for line in src.extractfile("jieba-0.42.1/jieba/dict.txt"):
            text, count, _ = line.decode("utf8").split()
            words[text] = max(words.get(text, 0), int(count))

    entries = []
    for ch, sounds in chars.items():
        for rank, sound in enumerate(sounds):
            if re.fullmatch("[a-z]{1,6}", sound):
                entries.append((max(1, words.get(ch, 1) // (1 if rank == 0 else 100)), sound, ch))
    for text, count in words.items():
        if not 2 <= len(text) <= 12 or not all(c in chars for c in text):
            continue
        readings = phrases.get(text) or [chars[c] for c in text]
        sounds = [syllable(row[0]) for row in readings]
        if len(sounds) == len(text) and all(re.fullmatch("[a-z]{1,6}", s) for s in sounds):
            entries.append((count, "'".join(sounds), text))
    with (DATA / "base.tsv").open("w", encoding="utf8", newline="\n") as out:
        for count, code, text in sorted(entries, key=lambda row: (-row[0], row[1], row[2])):
            out.write(f"{code}\t{text}\t{count}\n")
    print(len(entries), hashlib.sha256((DATA / "base.tsv").read_bytes()).hexdigest())


if __name__ == "__main__":
    generate()
