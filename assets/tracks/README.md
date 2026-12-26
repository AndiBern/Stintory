# Track data

The edge lines (white lines) and official turns of race tracks: the edges
are drawn under the laps on the compare map, the turns are the turns of the
turn analysis.

- `layouts/<id>.json`: one real layout's left and right edge lines, driven
  in one game, in that game's coordinates, and its turns
- `games.json`: each game's track key → the layout it uses, plus the
  rotation and shift from the layout's coordinates to the game's

A track without an entry in `games.json` has no edge lines (the compare map
shows the area driven in the user's own laps instead, if there are enough),
and its turns are found on the reference lap. The web UI (edge lines) and the `sy-tracks`
crate (the turns for the turn analysis) take these files in when they're
built.

The files are made with [`tools/track-edges`](../../tools/track-edges/README.md),
whose README also describes the format and how to drive the edge laps.
