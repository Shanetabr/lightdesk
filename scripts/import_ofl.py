"""Rebuild LightDesk's offline lighting profiles using Python 3.10+.

git clone https://github.com/OpenLightingProject/open-fixture-library.git target/ofl-snapshot
git -C target/ofl-snapshot checkout 424cf1f554a73bb6870c805a75f7eb09e236731b
python scripts/import_ofl.py target/ofl-snapshot

Only fixed, single-fixture controls are supported. Skip matrix insertions
and unsupported modes instead of guessing their byte layout. Unmapped slots
(e.g. macros, maintenance, dynamic channels and secondary wheels) retain
their position in each mode's footprint. Degrees default to the engine's
defaults when a source profile only specifies relative percentages.
"""

import argparse
import json
import subprocess
import uuid
from pathlib import Path

SOURCE = "https://github.com/OpenLightingProject/open-fixture-library"
COMMIT = "424cf1f554a73bb6870c805a75f7eb09e236731b"
OUTPUT = Path(__file__).resolve().parents[1] / "crates" / "ld-ui" / "assets"

LIGHTING = {
    "Moving Head", "Scanner", "Color Changer", "Dimmer", "Pixel Bar",
    "Strobe", "Blinder", "Matrix",
}
EXCLUDE = {"Laser", "Smoke", "Hazer", "Fan", "Stand"}
EMITTERS = {"red", "green", "blue", "white", "uv", "amber", "cyan", "magenta", "yellow"}
CONTINUOUS = {
    "Intensity": "intensity", "Pan": "pan", "Tilt": "tilt",
    "PanTiltSpeed": "pan_tilt_speed", "Zoom": "zoom", "Focus": "focus",
    "Frost": "frost", "Iris": "iris", "PrismRotation": "prism_rotation",
    "ColorTemperature": "cto",
}


def kind_of(fixture):
    categories = fixture["categories"]
    name = fixture["name"].lower()
    if "Moving Head" in categories or "Scanner" in categories:
        return "moving_head"
    if "Pixel Bar" in categories or "bar" in name:
        return "bar"
    if "par" in name:
        return "par"
    for kind in ("wash", "blinder", "spot", "beam", "strobe"):
        if kind in name or kind.title() in categories:
            return kind
    if "Dimmer" in categories and "Color Changer" not in categories:
        return "dimmer"
    return "other"


def capabilities(channel):
    if "capability" in channel:
        return [channel["capability"]]
    return channel["capabilities"]


def attribute_of(key, caps):
    types = {c["type"] for c in caps}
    if key.lower() in {"saturation", "hue"}:
        return None
    if types == {"ColorIntensity"}:
        color = caps[0]["color"].lower()
        return color if color in EMITTERS else None
    if len(types) == 1 and caps[0]["type"] in CONTINUOUS:
        return CONTINUOUS[caps[0]["type"]]
    if "ShutterStrobe" in types and types <= {"ShutterStrobe", "NoFunction"}:
        return "shutter"
    if "Prism" in types and types <= {"Prism", "NoFunction", "PrismRotation"}:
        return "prism"
    if "WheelSlot" in types:
        wheel = next(c.get("wheel", key) for c in caps if c["type"] == "WheelSlot")
        if "color" in wheel.lower():
            return "color_wheel"
        if "gobo" in wheel.lower():
            return "gobo"
    if types <= {"WheelSlotRotation", "NoFunction"} and "gobo" in key.lower():
        return "gobo_rotation"
    return None


def maximum(channel):
    bits = 8 * (1 + len(channel.get("fineChannelAliases", [])))
    if "dmxValueResolution" in channel:
        bits = int(channel["dmxValueResolution"].removesuffix("bit"))
    return 2**bits - 1


def default_value(attribute, channel):
    # Start dark. The physical motion range is centered when OFL omits a home value.
    if attribute == "intensity" or attribute in EMITTERS:
        return 0
    default = channel.get("defaultValue")
    if default is None:
        return 0.5 if attribute in ("pan", "tilt") else 0
    if isinstance(default, str):
        return float(default.removesuffix("%")) / 100
    return round(default / maximum(channel), 8)


def ranges_for(key, channel, wheels):
    # Slot metadata is meaningful only at the resolution the engine can address.
    if maximum(channel) != 255:
        return []
    ranges = []
    for cap in capabilities(channel):
        low, high = cap.get("dmxRange", [0, 255])
        entry = {"from": low, "to": high}
        if cap["type"] == "WheelSlot":
            slots = wheels.get(cap.get("wheel", key), {}).get("slots", [])
            number = cap.get("slotNumber")
            if not isinstance(number, int) or not 1 <= number <= len(slots):
                continue
            slot = slots[number - 1]
            entry["label"] = slot.get("name", f"{slot['type']} {number}")
            if slot["type"] == "Open":
                entry["color"] = [1, 1, 1]
            elif len(slot.get("colors", [])) == 1:
                rgb = bytes.fromhex(slot["colors"][0].removeprefix("#"))
                if len(rgb) == 3:
                    entry["color"] = [round(v / 255, 6) for v in rgb]
        elif cap["type"] == "ShutterStrobe":
            entry["label"] = cap["shutterEffect"]
        elif cap["type"] == "Prism":
            entry["label"] = cap.get("comment", "Prism")
        else:
            continue
        ranges.append(entry)
    return ranges


def controls(fixture):
    # OFL master groups can share template channels with individual pixels.
    # Include the whole-fixture group, keeping explicit OFL overrides first.
    available = fixture.get("availableChannels", {}).copy()
    matrix = fixture.get("matrix", {})
    groups = matrix.get("pixelGroups", {})
    names = [name for name, members in groups.items() if members == "all"]
    if any("Master" in row for plane in matrix.get("pixelKeys", []) for row in plane):
        names.append("Master")
    for name in names:
        for key, template in fixture.get("templateChannels", {}).items():
            channel = template.copy()
            if "fineChannelAliases" in channel:
                channel["fineChannelAliases"] = [
                    alias.replace("$pixelKey", name) for alias in channel["fineChannelAliases"]
                ]
            available.setdefault(key.replace("$pixelKey", name), channel)
    return available


def make_mode(mode, available, wheels, kind):
    keys = mode["channels"]
    if len(keys) > 512 or any(isinstance(key, dict) for key in keys):
        return None
    # Reserved program selectors stay at byte 0 in the engine. Resolve
    # aliases only where OFL explicitly identifies that value as inactive.
    aliases = {}
    for key in keys:
        if key in available:
            first = capabilities(available[key])[0]
            if first["type"] == "NoFunction" and first.get("dmxRange", [0])[0] == 0:
                aliases.update(first.get("switchChannels", {}))
    keys = [aliases.get(key, key) for key in keys]
    offsets = {key: i for i, key in enumerate(keys) if key is not None}
    if len(offsets) != len(keys) - keys.count(None):
        return None
    channels = []
    used = set()
    for key, offset in offsets.items():
        if key not in available:
            continue
        channel = available[key]
        caps = capabilities(channel)
        attribute = attribute_of(key, caps)
        if any(c.get("brightnessEnd") == "off" for c in caps):
            return None
        if not attribute and any(c["type"] == "Intensity" for c in caps):
            return None
        if not attribute or any("switchChannels" in cap for cap in caps):
            continue
        # Multiple simultaneous independent controls for one attribute cannot
        # be addressed by LightDesk's one-value-per-attribute programmer.
        if attribute in used:
            if attribute in EMITTERS or attribute in {"intensity", "pan", "tilt"}:
                return None
            continue
        used.add(attribute)
        entry = {"attribute": attribute, "offset": offset}
        fine = channel.get("fineChannelAliases", [])
        if any(alias in offsets for alias in fine[1:]):
            return None
        if fine and fine[0] in offsets:
            entry["fine_offset"] = offsets[fine[0]]
        default = default_value(attribute, channel)
        if default:
            entry["default"] = default
        if attribute in ("shutter", "color_wheel", "gobo", "prism"):
            ranges = ranges_for(key, channel, wheels)
            if ranges:
                entry["ranges"] = ranges
        channels.append(entry)

    if not used.intersection(EMITTERS | {"intensity"}):
        return None
    if (kind == "moving_head" or {"pan", "tilt"} & used) and not {"pan", "tilt"} <= used:
        return None
    # With a dedicated dimmer the shutter should pass steady light when
    # intensity is raised. Use only an explicit open range from the profile.
    if "intensity" in used and "shutter" in used:
        shutter = next(c for c in channels if c["attribute"] == "shutter")
        for slot in shutter.get("ranges", []):
            if slot["label"] == "Open":
                shutter["default"] = round(((slot["from"] + slot["to"]) // 2) / 255, 8)
                break
    return {"name": mode["name"], "footprint": len(keys), "channels": channels}


def physical(fixture, available):
    lens = fixture.get("physical", {}).get("lens", {})
    low, high = lens.get("degreesMinMax", [25, 25])
    result = {"pan_range": 540, "tilt_range": 270,
              "beam_angle_min": low, "beam_angle_max": high}
    for channel in available.values():
        cap = channel.get("capability", {})
        if cap.get("type") not in ("Pan", "Tilt"):
            continue
        start, end = (cap.get(k, "") for k in ("angleStart", "angleEnd"))
        if start.endswith("deg") and end.endswith("deg"):
            angle = abs(float(end[:-3]) - float(start[:-3]))
            if angle > 0:
                result[cap["type"].lower() + "_range"] = angle
    return result


def generate(root):
    manufacturers = json.loads((root / "manufacturers.json").read_text(encoding="utf-8"))
    sources = {
        path.relative_to(root).with_suffix("").as_posix(): json.loads(path.read_text(encoding="utf-8"))
        for path in root.glob("*/*.json")
    }
    for key, entry in sorted(sources.items()):
        if "redirectTo" in entry and entry["reason"] != "SameAsDifferentBrand":
            continue
        fixture = sources[entry.get("redirectTo", key)]
        categories = set(fixture["categories"])
        if not categories.intersection(LIGHTING) or categories.intersection(EXCLUDE):
            continue
        available = controls(fixture)
        kind = kind_of(fixture)
        modes = []
        for mode in fixture["modes"]:
            converted = make_mode(mode, available, fixture.get("wheels", {}), kind)
            if converted:
                modes.append(converted)
        if not modes:
            continue
        yield {
            "id": str(uuid.uuid5(uuid.NAMESPACE_URL, "https://open-fixture-library.org/" + key)),
            "manufacturer": manufacturers[key.split("/")[0]]["name"],
            "model": entry["name"],
            "kind": kind,
            "modes": modes,
            "physical": physical(fixture, available),
        }


def verify(profiles):
    assert len({p["id"] for p in profiles}) == len(profiles)
    for profile in profiles:
        modes = profile["modes"]
        assert len({mode["name"] for mode in modes}) == len(modes), profile["model"]
        for mode in modes:
            assert 1 <= mode["footprint"] <= 512
            occupied = set()
            for channel in mode["channels"]:
                assert 0 <= channel.get("default", 0) <= 1
                for key in ("offset", "fine_offset"):
                    if key in channel:
                        offset = channel[key]
                        assert offset not in occupied and 0 <= offset < mode["footprint"]
                        occupied.add(offset)
                for slot in channel.get("ranges", []):
                    assert 0 <= slot["from"] <= slot["to"] <= 255


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    root = parser.parse_args().source
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
    if head != COMMIT:
        parser.error(f"Expected Open Fixture Library commit {COMMIT}")
    profiles = sorted(generate(root / "fixtures"), key=lambda p: (p["manufacturer"].casefold(), p["model"].casefold()))
    verify(profiles)
    OUTPUT.mkdir(parents=True, exist_ok=True)
    lines = [json.dumps(p, separators=(",", ":"), ensure_ascii=False) for p in profiles]
    (OUTPUT / "fixtures.json").write_text("[\n" + ",\n".join(lines) + "\n]\n", encoding="utf-8", newline="\n")
    license_text = (root / "LICENSE").read_text(encoding="utf-8")
    attribution = f"LightDesk fixture data adapted from Open Fixture Library\n{SOURCE}/tree/{COMMIT}\n\n"
    (OUTPUT / "OFL-LICENSE.txt").write_text(attribution + license_text, encoding="utf-8", newline="\n")
    print(len(profiles), "fixtures,", sum(len(p["modes"]) for p in profiles), "modes,",
          len({p["manufacturer"] for p in profiles}), "manufacturers")


if __name__ == "__main__":
    main()
