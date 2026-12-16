"""Keep flake.nix on the WebRTC tag used by the patched, vendored build crate."""

import os
import re
import sys
from pathlib import Path

CRATE_TAG = re.compile(r'pub const WEBRTC_TAG: &str = "([^"]+)";')
VALID_TAG = re.compile(r"webrtc-[0-9a-f]{7,40}")
FLAKE_TAG = re.compile(r"(livekit/rust-sdks/releases/download/)([^/]+)/")


def crate_tag(lib_rs: str) -> str:
    matches = CRATE_TAG.findall(lib_rs)
    if len(matches) != 1 or not VALID_TAG.fullmatch(matches[0]):
        raise ValueError("missing, ambiguous or invalid WEBRTC_TAG")
    return matches[0]


def flake_tag(flake_nix: str) -> str:
    tags = {match.group(2) for match in FLAKE_TAG.finditer(flake_nix)}
    if len(tags) != 1:
        raise ValueError(f"expected one libwebrtc tag in flake.nix, found {sorted(tags)}")
    return tags.pop()


def retag(flake_nix: str, tag: str) -> str:
    if not VALID_TAG.fullmatch(tag):
        raise ValueError("invalid WEBRTC_TAG")
    return FLAKE_TAG.sub(lambda match: f"{match.group(1)}{tag}/", flake_nix)


def main() -> int:
    # Cargo patches this crate to the vendored copy. Read the actual build input
    # directly rather than fetching a potentially different registry archive.
    expected = crate_tag(Path("vendor/webrtc-sys-build/src/lib.rs").read_text(encoding="utf-8"))
    flake_path = Path("flake.nix")
    flake = flake_path.read_text(encoding="utf-8")
    current = flake_tag(flake)
    print(f"Vendored WebRTC expects {expected}, flake.nix has {current}")
    if current == expected:
        return 0
    flake_path.write_text(retag(flake, expected), encoding="utf-8")
    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a", encoding="utf-8") as file:
            file.write(f"tag={expected}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
