#!/usr/bin/env python3
"""joaat (Jenkins one-at-a-time, RAGE): hash de nombres en minúsculas.
Uso: python joaat.py adder weapon_pistol ...   -> imprime NAME 0xHASH (y bytes LE)"""
import sys

def joaat(s: str) -> int:
    h = 0
    for b in s.lower().encode("utf-8"):
        h = (h + b) & 0xFFFFFFFF
        h = (h + (h << 10)) & 0xFFFFFFFF
        h ^= h >> 6
    h = (h + (h << 3)) & 0xFFFFFFFF
    h ^= h >> 11
    h = (h + (h << 15)) & 0xFFFFFFFF
    return h

if __name__ == "__main__":
    assert joaat("adder") == 0xB779A091, "vector de prueba GTA V falla"
    for n in sys.argv[1:]:
        v = joaat(n)
        print(f"{n} 0x{v:08X}  bytes LE: {v.to_bytes(4,'little').hex(' ')}")
