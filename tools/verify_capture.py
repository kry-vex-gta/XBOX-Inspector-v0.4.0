"""Independently verify Inspector RGBA files and XML from renderdoccmd convert."""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import xml.etree.ElementTree as ET


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def check_frame(scene, path, events):
    pixels = path.read_bytes()
    assert len(pixels) == 4096 * 4, "unexpected RGBA size"
    recorded = next(event for event in events if event["kind"] == "pixels")
    assert sha256(pixels) == recorded["sha256"], "readback hash mismatch"

    colors = Counter(pixels[i:i + 4].hex() for i in range(0, len(pixels), 4))
    expected = (
        {"000000ff": 2944, "ff0000ff": 1152}
        if scene == "triangle"
        else {
            "000000ff": 1792,
            "ff0000ff": 576,
            "00ff00ff": 576,
            "0000ffff": 576,
            "ffff00ff": 576,
        }
    )
    assert colors == expected, "unexpected color histogram"
    assert recorded["nonblack"] == 4096 - colors["000000ff"]
    return dict(colors)


def check_capture(xml):
    chunks = ET.parse(xml).findall(".//chunk")
    draw_vertices = [
        int(chunk.findtext("*[@name='VertexCountPerInstance']"))
        for chunk in chunks if chunk.attrib["name"].endswith("::DrawInstanced")
    ]
    present = sum(chunk.attrib["name"] == "IDXGISwapChain::Present" for chunk in chunks)
    dispatch = sum(chunk.attrib["name"].endswith(("::Dispatch", "::DispatchMesh")) for chunk in chunks)
    assert len(draw_vertices) == 1 and present == 1 and dispatch == 0
    original = xml.with_suffix("")
    return {
        "file": original.name,
        "sha256": sha256(original.read_bytes()),
        "draw_vertices": draw_vertices[0],
        "presents": present,
        "dispatches": dispatch,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("runtime", type=Path)
    parser.add_argument("captures", type=Path)
    args = parser.parse_args()
    evidence = json.loads((args.runtime / "runtime-evidence.json").read_text(encoding="utf-8"))
    frames = {}
    for fixture in evidence["fixtures"]:
        scene = fixture["scene"]
        frames[scene] = check_frame(scene, args.runtime / f"{scene}.rgba", fixture["events"])
    assert frames.keys() == {"triangle", "textured-quad"}
    captures = sorted(
        (check_capture(path) for path in args.captures.glob("*.rdc.xml")),
        key=lambda item: item["draw_vertices"],
    )
    assert [item["draw_vertices"] for item in captures] == [3, 6]
    print(json.dumps({"frames": frames, "captures": captures}, indent=2))


if __name__ == "__main__":
    main()
