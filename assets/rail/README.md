# Rail icons

Home uses Lucide's `house`; Direct uses `messages-square` from
https://github.com/lucide-icons/lucide/tree/main/icons (retrieved 2026-11-23).
See LICENSE for upstream notices. SVG dimensions are set to 96 × 96 for raster
export with resvg 0.46; path geometry is unchanged. The checked-in transparent
PNGs avoid a runtime SVG dependency, icon font, or network request. The client
recolors their alpha masks with the terminal theme's muted/accent color.

All navigation tiles use the same five-column, three-row box. Images use contain
fit in the full box; initials are centered text. Selection markers are absolute
children and do not consume horizontal layout space. Inactive markers are hidden
so they do not cover image pixels.

Terminals without supported native images retain HM/DM text. Modal opacity,
sidebar visibility, rail clipping, and theme changes also apply to local icons.

`demo-space.svg` is original ode demo artwork: a sunset mountain landscape clipped
to a circle. Its 64 × 64 PNG has the same transparent-corner geometry as real
avatars normalized by the backend; it is local and works fully offline.
