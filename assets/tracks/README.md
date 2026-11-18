# Track data

The edge lines (white lines) of race tracks, for drawing them under the laps
on the compare map.

- `layouts/<id>.json`: one real layout's left and right edge lines, driven
  in one game, in that game's coordinates
- `games.json`: each game's track key → the layout it uses, plus the
  rotation and shift from the layout's coordinates to the game's

A track without an entry in `games.json` has no edge lines. The web UI
imports these files when it's built (`web/src/lib/charts/track-edges.ts`).

The files are made with [`tools/track-edges`](../../tools/track-edges/README.md),
whose README also describes the format and how to drive the edge laps.
