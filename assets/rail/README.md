# Rail icons

Home uses Lucide's `house`; Direct uses `messages-square`; the Space switcher
uses `ellipsis`, from
https://github.com/lucide-icons/lucide/tree/main/icons (retrieved 2026-11-23).
See LICENSE for upstream notices. SVG dimensions are set to 96 × 96 for raster
export with resvg 0.46; path geometry is unchanged. The checked-in transparent
PNGs avoid a runtime SVG dependency, icon font, or network request. The client
recolors their alpha masks with the terminal theme's muted/accent color.

All navigation tiles use the same six-column, three-row box. The artwork is
centered in the middle four columns, with equal one-column gutters. The left
gutter holds the selection/focus marker, so it cannot cut into the image. Images
use contain fit; initials are centered text. Inactive markers are hidden.

Auto appearance preserves terminal-default background color intent across the
whole rail, including padding, gaps, markers, and the switcher. It must not bake
in an RGB snapshot: Rex can change how the default background looks on blur.

Terminals without supported native images retain HM/DM text. Modal opacity,
sidebar visibility, rail clipping, and theme changes also apply to local icons.
Rail graphics remain visible beside the Space picker, which sits outside the
rail whenever it is shown. Other dialogs still suppress these graphics to avoid
painting them over dialog content.

`demo-space.svg` is original ode demo artwork: a sunset mountain landscape clipped
to a circle. Its 64 × 64 PNG has the same transparent-corner geometry as real
avatars normalized by the backend; it is local and works fully offline.

Rail artwork is fitted in physical pixels on a transparent canvas, then displayed
with Fill. This avoids native Contain rounding fractional image heights to whole
terminal rows (which can turn small circles into ovals). The canvas uses the host's
latest pixel/cell resolution and is refreshed after resolution changes. Until a
terminal supplies dimensions, the fallback cell aspect is 2:1.

The sidebar shows the selected scope as a plain heading, with no duplicate
switcher. When the rail is hidden in narrow layouts, use Ctrl+Shift+P → Switch space.
Ctrl+P continues to open the room picker with the current scope first.
