"""Compile the existing pixel kernel for the onefile executable at build time."""

import os
from pathlib import Path


def main() -> None:
    # Nested njit helpers must also work on CPUs older than the build machine.
    os.environ["NUMBA_CPU_NAME"] = "generic"
    from numba import from_dtype, types
    from numba.pycc import CC

    from neko_terminal._draw import draw
    from neko_terminal.geometry import PRIMITIVE

    output = Path(__file__).resolve().parents[1] / "build" / "renderer"
    output.mkdir(parents=True, exist_ok=True)
    compiler = CC("_temineko_draw")
    compiler.output_dir = str(output)
    f64 = types.float64
    result = types.Tuple((types.uint8[:, ::1], f64, f64))
    signature = result(from_dtype(PRIMITIVE)[::1], f64[::1], types.intp, types.intp, f64, f64, f64, f64, f64, f64[::1])
    compiler.export("draw", signature)(draw.py_func)
    compiler.compile()


if __name__ == "__main__":
    main()
