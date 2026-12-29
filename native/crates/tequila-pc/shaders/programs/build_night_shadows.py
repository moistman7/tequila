"""Reproduce the Native RX 6800 shader tested by zadyma. Use Windows SDK 10.0.26100.0 DXC."""
from pathlib import Path
import os
import subprocess
import tempfile

GAIN = """
// Exposure is a proxy for lighting conditions. Preserve black and leave
// post-exposure linear luma >= 0.08 alone. Fade out at either end of the range.
float nightGain(float y, float a)
{
    float fade = saturate(1.0f - a / 0.60f);
    float w = smoothstep(0.015f, 0.055f, a) * fade * fade * fade;
    float t = saturate(1.0f - y * 12.5f);
    float t2 = t*t;
    return 1.0f + (3.0f * w) * t2 * t2 * t;
}
"""


def main():
    out = Path(__file__).resolve().parent
    stem = "7c649c422f6208e4.pixel"
    root = out.parents[4]
    folder = root / "native-shaders" / "replace"
    if not folder.is_dir():
        folder = root / "shaders" / "replace"
    source = folder / (stem + ".hlsl")
    text = source.read_text(encoding="utf-8")
    anchor = "color = finite_hdr(max(color * inp.tc0.z, 0.0f));"
    if text.count(anchor) != 1 or text.count("struct PSInput") != 1:
        raise RuntimeError("Review the current upscaled tone mapper before rebuilding")
    text = text.replace("struct PSInput", GAIN + "\nstruct PSInput")
    text = text.replace(anchor, anchor + "\n        color *= nightGain(dot(color,float3(.2125f,.7154f,.0721f)),inp.tc0.z);")
    with tempfile.TemporaryDirectory() as tmp:
        shader = Path(tmp) / source.name
        shader.write_text(text, encoding="utf-8")
        dxil = shader.with_suffix(".dxil")
        subprocess.run([os.environ.get("DXC", "dxc"), "-T", "ps_6_6", "-E", "main",
                        "-HV", "2021", "-O3", "-Qstrip_reflect", "-Qstrip_debug",
                        "-Fo", dxil, shader], check=True)
        (out / dxil.name).write_bytes(dxil.read_bytes())


if __name__ == "__main__":
    main()
