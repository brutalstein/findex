"""Rewrites a benchmark question the way coding agents phrase their requests.

The answer does not change, only the wording around it. Both lists were written before any system
was scored on them. DEV may be looked at while developing; HELD_OUT is only for the final run.
"""
from __future__ import annotations

import hashlib
import re

SMALL = set("a an and are as at be by do does for from how i in is it its of on or that the this to what when where which "
            "who why with".split())
DEV = (
    "Find the code responsible for {q}. I need to modify it, so list the most relevant files first.",
    "I'm fixing a bug in this repository related to {q}. Which files should I read before making changes?",
    "Search the codebase for {q} and show me where it is implemented, including anything that might break.",
    "{keywords} implementation function class file",
    "Task: {q}\nContext: the user reported that this does not work as expected. Locate the entry point and the core logic.",
    "{q} ile ilgili kodu bul, hangi dosyayı değiştirmem gerekiyor?",
)
HELD_OUT = (
    "We need to extend {q}. Give me the files I have to touch and explain how they fit together.",
    "Before refactoring, help me understand {q}: where does it live and who depends on it?",
    "As part of a code review I want to verify {q}. Point me to the exact source file.",
    "{q} - failing in production, please investigate the root cause and propose a patch",
    "Let's add logging around {q}; open the right module for me.",
    "Şu özelliği inceliyorum: {q}. İlgili kaynak dosyayı göster, sonra düzelteceğim.",
)


def rewrite(question: str, templates: tuple[str, ...]) -> str:
    digest = hashlib.sha256(question.encode()).digest()
    words = [w for w in re.findall(r"[\w.:]+", question) if w.lower() not in SMALL]
    return templates[digest[0] % len(templates)].format(q=question.rstrip("?."), keywords=" ".join(words))
