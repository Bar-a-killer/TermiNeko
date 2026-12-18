"""Render with the packaged native kernel or the source installation's JIT kernel."""

import sys

import numpy as np

from .geometry import primitives

if getattr(sys, "frozen", False):
    from _temineko_draw import draw
else:
    from ._draw import draw


def render(pose, w, h, scale, x, facing, lift=0.0, twist=0.0, coat=None):
    return draw(
        primitives(pose),
        np.asarray(pose.array(), dtype=float),
        w,
        h,
        float(scale),
        float(x),
        float(facing),
        float(lift),
        float(twist),
        np.array(
            [] if coat is None else [coat.stripes, coat.chest / 100, coat.front / 100, coat.rear / 100, coat.tip / 100],
            dtype=float,
        ),
    )
