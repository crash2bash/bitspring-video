"""The upscaling network, and its shader.

The network has the size and shape of ArtCNN C4F16 (https://github.com/Artoriuz/ArtCNN): luma
in, a 3x3 convolution to 16 channels, four more with ReLU, one without, the first one's result
added back, a last one to 4 channels, and those laid out as the four pixels each input pixel
becomes. 12,340 numbers.

    net.py write weights.pt out.glsl "BitSpring Film C4F16" [about.txt]   weights to a shader
    net.py read in.glsl weights.pt                            a shader of this layout to weights

The shader is in mpv's format and pass for pass what ArtCNN's own generator writes (the
"Generate compute shader" cell of its Notebooks/ArtCNN_C_Keras.ipynb), so that whatever runs
ArtCNN_C4F16.glsl runs ours: eight compute passes hooked on LUMA, 16-bit floats where the
card has them, the same //!WHEN. Reading ArtCNN's shader and writing it again gives its text
back to the byte, which is how the writer is checked (`net.py check <ArtCNN_C4F16.glsl>`).
"""
import re
import sys

import numpy as np
import torch
from torch import nn
import torch.nn.functional as F

FILTERS = 16

# ArtCNN's shader code is under the MIT licence, and so the notice stays with what is written
# in its form.
NOTICE = """// MIT License

// Copyright (c) 2024 Joao Chrisostomo, Kacper Michajłow

// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:

// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.

// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

"""

FLOATS = """
#extension GL_EXT_shader_explicit_arithmetic_types_float16 : enable
#ifdef GL_EXT_shader_explicit_arithmetic_types_float16
#	define V4 f16vec4
#	define M4 f16mat4
#	define F float16_t
#else
#	define V4 vec4
#	define M4 mat4
#	define F float
#endif

"""

WHEN = "//!WHEN OUTPUT.w LUMA.w / 1.3 > OUTPUT.h LUMA.h / 1.3 > *"


class Net(nn.Module):
    """Luma in [0, 1] as the shader sees it (a video's code values over the largest one), at
    [N, 1, H, W]; the same at twice the size out. Not clamped: the shader's last pass does that."""

    def __init__(self, filters=FILTERS):
        super().__init__()
        self.convs = nn.ModuleList(
            [nn.Conv2d(1, filters, 3, padding=1)]
            + [nn.Conv2d(filters, filters, 3, padding=1) for _ in range(5)]
            + [nn.Conv2d(filters, 4, 3, padding=1)])

    def forward(self, x):
        first = self.convs[0](x)
        x = first
        for conv in self.convs[1:5]:
            x = F.relu(conv(x))
        x = self.convs[5](x) + first
        return F.pixel_shuffle(self.convs[6](x), 2)


def tiles(channels):
    """How a layer's channels, four to a texel, are laid side by side: (across, down)."""
    area = -(-channels // 4)
    for w in range(int(area ** 0.5), 0, -1):
        if area % w == 0:
            return max(w, area // w), min(w, area // w)


def write_glsl(state, name, about=""):
    """The shader's text for a Net's weights. `name` is what the passes are called; `about`
    is put at the head as comments, before ArtCNN's notice."""
    layers = [(state[f"convs.{i}.weight"].float().cpu().numpy(), state[f"convs.{i}.bias"].float().cpu().numpy())
              for i in range(7)]
    saved = ["conv2d"] + [f"conv2d_{i}" for i in range(1, 7)]
    number = lambda values: ", ".join(str(np.float32(v)) for v in values)
    out = "".join(f"// {line}".rstrip() + "\n" for line in about.splitlines()) + ("\n" if about else "") + NOTICE
    for i, (weight, bias) in enumerate(layers):
        channels_out, channels_in = weight.shape[:2]
        across, down = tiles(channels_out)
        across_in, down_in = tiles(channels_in)
        relu = 1 <= i <= 4
        title = saved[i].title().replace("_", "-") + ("-ReLU" if relu else "")
        out += f"//!DESC {name} ({title})\n"
        out += f"//!COMPUTE {12 * across} {16 * down} 12 16\n//!HOOK LUMA\n"
        out += "//!BIND LUMA\n" if i == 0 else "//!BIND conv2d\n//!BIND conv2d_5\n" if i == 6 else f"//!BIND {saved[i - 1]}\n"
        out += f"//!SAVE {saved[i]}\n//!WIDTH LUMA.w {float(across)} *\n//!HEIGHT LUMA.h {float(down)} *\n"
        out += "//!COMPONENTS 4\n" + WHEN + FLOATS
        kind, matrix = ("F", "V4") if i == 0 else ("V4", "M4")
        groups_in = across_in * down_in
        out += "const ivec2 ksize = ivec2(3, 3);\nconst ivec2 offset = ksize / 2;\n"
        out += "const ivec2 wg_size = ivec2(gl_WorkGroupSize);\nconst ivec2 isize = wg_size + ksize - 1;\n"
        out += f"shared {kind} inp[{groups_in}][isize.y][isize.x];\n"
        out += "void hook() {\n"
        out += "    const uvec2 local_xy = gl_LocalInvocationID.xy;\n"
        out += "    ivec2 base = ivec2(gl_WorkGroupID) * wg_size;\n"
        out += "    for (uint y = local_xy.y; y < isize.y; y += wg_size.y) {\n"
        out += "        for (uint x = local_xy.x; x < isize.x; x += wg_size.x) {\n"
        out += f"            const ivec2 input_base = (base + ivec2(x,y) - offset) * ivec2({across_in}, {down_in});\n"
        for z in range(groups_in):
            at = f"input_base + ivec2({z % across_in}, {z // across_in}), 0)"
            if i == 0:
                out += f"            inp[{z}][y][x] = F(LUMA_mul * texelFetch(LUMA_raw, {at}.x);\n"
            elif i == 6:  # the last convolution takes the first one's result added to the sixth's
                out += f"            inp[{z}][y][x] = V4(conv2d_5_mul * texelFetch(conv2d_5_raw, {at} + conv2d_mul * texelFetch(conv2d_raw, {at});\n"
            else:
                out += f"            inp[{z}][y][x] = V4({saved[i - 1]}_mul * texelFetch({saved[i - 1]}_raw, {at});\n"
        out += "        }\n    }\n\n    barrier();\n"
        groups_out = across * down
        for g in range(groups_out):
            out += f"    V4 result{g} = V4({number(bias[g * 4:g * 4 + 4])});\n"
        for z in range(groups_in):
            for y in range(3):
                for x in range(3):
                    out += f"    const {kind} inp_{z}_{x}_{y} = inp[{z}][local_xy.y + {y}][local_xy.x + {x}];\n"
            for g in range(groups_out):
                for y in range(3):
                    for x in range(3):
                        # A matrix is written a column at a time: one input channel's share of each output.
                        block = weight[g * 4:g * 4 + 4, z * 4:z * 4 + 4, y, x].T
                        out += f"    result{g} += {matrix}({number(block.flatten())}) * inp_{z}_{x}_{y};\n"
        out += f"    const ivec2 output_base = ivec2(gl_GlobalInvocationID) * ivec2({across}, {down});\n"
        for g in range(groups_out):
            value = f"max(result{g}, V4(0.0))" if relu else f"result{g}"
            out += f"    imageStore(out_image, output_base + ivec2({g % across}, {g // across}), {value});\n"
        out += "}\n\n"
    out += f"//!DESC {name} (Depth-To-Space)\n//!COMPUTE 12 16 12 16\n//!HOOK LUMA\n//!BIND conv2d_6\n"
    out += "//!WIDTH LUMA.w 2.0 *\n//!HEIGHT LUMA.h 2.0 *\n//!COMPONENTS 4\n" + WHEN + FLOATS
    out += "void hook() {\n"
    out += "    vec4 result = vec4(0.0, 0.0, 0.0, 1.0);\n"
    out += "    vec2 f0 = fract(conv2d_6_pos * conv2d_6_size);\n"
    out += "    ivec2 i0 = ivec2(f0 * vec2(2.0));\n"
    out += "    result.x = conv2d_6_tex((vec2(0.5) - f0) * conv2d_6_pt + conv2d_6_pos)[i0.y * 2 + i0.x];\n"
    out += "    imageStore(out_image, ivec2(gl_GlobalInvocationID), clamp(result, 0.0, 1.0));\n"
    out += "}\n"
    return out


def read_glsl(text):
    """A Net's weights from a shader that write_glsl, or ArtCNN's generator, wrote."""
    state = {}
    passes = re.split(r"(?m)^//!DESC ", text)[1:]
    assert len(passes) == 8, f"{len(passes)} passes, not the eight of a C4 network"
    numbers = lambda s: [float(v) for v in s.split(",")]
    for i, body in enumerate(passes[:7]):
        bias = [v for g in re.findall(r"V4 result\d+ = V4\(([^)]*)\);", body) for v in numbers(g)]
        lines = re.findall(r"result(\d+) \+= (?:V4|M4)\(([^)]*)\) \* inp_(\d+)_(\d+)_(\d+);", body)
        channels_in = 1 if i == 0 else 4 * (1 + max(int(z) for _, _, z, _, _ in lines))
        weight = np.zeros((len(bias), channels_in, 3, 3), np.float32)
        for g, values, z, x, y in lines:
            g, z, x, y = int(g), int(z), int(x), int(y)
            block = np.array(numbers(values), np.float32)
            if i == 0:
                weight[g * 4:g * 4 + 4, 0, y, x] = block
            else:
                weight[g * 4:g * 4 + 4, z * 4:z * 4 + 4, y, x] = block.reshape(4, 4).T
        state[f"convs.{i}.weight"] = torch.from_numpy(weight)
        state[f"convs.{i}.bias"] = torch.tensor(bias, dtype=torch.float32)
    return state


def main():
    if len(sys.argv) in (5, 6) and sys.argv[1] == "write":
        state = torch.load(sys.argv[2], map_location="cpu", weights_only=True)
        about = open(sys.argv[5], encoding="utf-8").read() if len(sys.argv) == 6 else ""
        with open(sys.argv[3], "w", encoding="utf-8") as f:
            # train.py keeps two sets: the running mean is the one that is scored and shipped
            f.write(write_glsl(state.get("ema", state.get("net", state)), sys.argv[4], about))
    elif len(sys.argv) == 4 and sys.argv[1] == "read":
        torch.save(read_glsl(open(sys.argv[2], encoding="utf-8").read()), sys.argv[3])
    elif len(sys.argv) == 3 and sys.argv[1] == "check":
        text = open(sys.argv[2], encoding="utf-8").read()
        name = re.search(r"//!DESC (.*) \(Conv2D\)", text).group(1)
        state = read_glsl(text)
        Net().load_state_dict(state)
        again = write_glsl(state, name)
        print("the same to the byte" if again == text else "differs", f"({sum(v.numel() for v in state.values())} numbers)")
        sys.exit(again != text)
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
