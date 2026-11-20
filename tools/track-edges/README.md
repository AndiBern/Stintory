# Track edges

`track-edges` builds the edge lines of a track (the white lines) from two
laps you drive yourself: one with the left tires on the left line, one with
the right tires on the right line. The results go into the track data
folder [`assets/tracks/`](../../assets/tracks/):

- `layouts/<id>.json`: one real layout's two edge lines, in the coordinates
  of the game it was driven in
- `games.json`: for each game's track, the layout it uses and the rotation
  and shift from the layout's coordinates to the game's

The compare map draws the track between the two edges under the laps
(`web/src/lib/charts/track-edges.ts`), and the turn analysis uses the
layout's turns (section 7) as the track's official turns (`sy-tracks`). Both
take the files in when they're built, so new data needs a new build of the
app and the server.

No game sends its track edges in a form we can ship, and open data doesn't
fit the games well enough. TUM's racetrack database, aligned to recorded
laps, was 0.7–2.6 m off LMU's own edges (median) and up to 5 m in chicanes.
Driven edges at Silverstone in LMU were 0.05 m off (median, 90 % within
0.18 m).

Games that model the same layout differ only by their coordinate system. So
a layout is driven once, in any game, and each further game needs one edge
lap to find its rotation and shift (section 5).

## 1. Record the edge laps

1. In Stintory, turn on *Settings → Advanced → Keep raw recordings*.
2. Start a practice session, alone on track if you can. Don't use
   flashbacks or rewinds on the edge laps.
3. Drive:
   - the out-lap as usual,
   - **left lap**: the outer edge of the left tires on the left white line,
   - a normal lap (you can't switch sides at the start line),
   - **right lap**: the outer edge of the right tires on the right white
     line.
4. Drive slowly and steadily (40–80 km/h), also through the turns. The
   car shouldn't slide: the tool assumes it points where it goes.
5. Use a camera where you can see the tires and the line (chase cam). Stay on
   the white line where curbs are outside it. Where there is no line (pit
   entry and exit), follow the edge of the asphalt.
6. If you drift off the line, steer back and keep going. Note roughly
   where.
7. If a turn is too tight to stay on the line, stop, reverse a little in
   reverse gear and go on along the line. The tool leaves out the reversing
   and uses the drive after it (see section 4).
8. Note the car. You need its half width (see below).

The raw recording is in `<data>/raw/<game>-<session>.syraw`. Copy it out, for
example to `telemetry_examples/<GAME>/` (ignored by git).

## 2. Find the lap numbers

```sh
cargo run --release -p sy-track-edges -- laps telemetry_examples/LMU/lmu-….syraw
```

```text
session 0: Le Mans Ultimate · Silverstone Grand Prix Circuit - WEC (5.87 km) (lmu:silverstone_grand_prix_circuit_wec:5869) · BMW M4 LMGT3

  lap  session  game lap  time      driven    avg speed  flags
    0        0         0   345.6 s    5958 m     62 km/h  out
    1        0         1   497.3 s    5926 m     43 km/h
    2        0         2   191.9 s    5835 m    110 km/h
    3        0         3   471.9 s    5846 m     45 km/h  incomplete
```

The edge laps are the slow ones. Use the number in the first column. Several
`.syraw` files of the same game can be given at once.

## 3. Build a layout

Run from the repository root:

```sh
cargo run --release -p sy-track-edges -- build telemetry_examples/LMU/lmu-….syraw \
  --layout silverstone-gp --name "Silverstone Grand Prix Circuit" \
  --left 1 --right 3 --half-width 1.0 --svg silverstone.svg
```

This writes `assets/tracks/layouts/silverstone-gp.json` and adds the game's
track to `assets/tracks/games.json` with no rotation and no shift.

| Option | Meaning |
|---|---|
| `--layout` | the layout's id: lower-case letters, digits and dashes. One id per real layout (e.g. `silverstone-gp`, `silverstone-national`) |
| `--name` | the layout's name (default: the game's track name) |
| `--left`, `--right` | the edge laps (first column of `laps`) |
| `--half-width` | meters from the car's center to the outer edge of its tires |
| `--replace` | drive an existing layout again (see below) |
| `--data` | the track data folder (default `assets/tracks`) |
| `--svg` | a check plot: open it in a browser and zoom in |
| `--spacing` | meters between the points of the edge lines (default 1) |

If the tool says the left lap runs to the right of the right lap, the two lap
numbers are swapped.

An existing layout is only overwritten with `--replace`. The new lines are in
the coordinates of the game they were driven in, so every other game's entry
for that layout is removed from `games.json` (the tool lists them) and needs
`align` again.

### Half widths

| Car | Half width | Source |
|---|---|---|
| BMW M4 LMGT3 (LMU) | 1.0 m | measured: LMU put its edge 1.00 m from the car's center with the tires on the line |
| F1 car, 2025 (F1 25) | 1.0 m | 2.0 m maximum width by the regulations, at the tires |
| F1 car, 2026 (F1 25 Season Pack) | 0.95 m | 1.9 m maximum width by the 2026 regulations |

For another car, use half its width across the outer edges of the tires.

## 4. Check the result

The tool prints a report. From the Silverstone layout in LMU:

```text
Le Mans Ultimate · Silverstone Grand Prix Circuit - WEC (5.87 km) · BMW M4 LMGT3
edges: left 5932 m, right 5839 m (5933 + 5840 points, 1 m apart)
open ends at the line: left 1.0 m, right 1.0 m (…)
track width: median 14.77 m, 10–90 % 12.17 … 15.19 m
game: left lap, car center to the game's edge: median 1.00 m, 10–90 % 0.90 … 1.12 m (…)
game: right lap, car center to the game's edge: median 1.00 m, 10–90 % 0.88 … 1.11 m (…)
game: its edge points (all laps) to the edges: median 0.05 m, 10–90 % 0.01 … 0.18 m, 1 % over 0.5 m (12736 points)
other laps: outer tire more than 0.3 m beyond a line in 13.0 % of samples, more than 2 m in 1.8 % (…)
```

- **open ends**: about the point spacing. More than a few meters means a
  lap stopped short of the line, and that piece of edge is missing.
- **reversed** (only if an edge lap was reversed): where along the edge.
  The edge there is the one driven after reversing, and the stretch driven
  before it beyond that point is left out, because the car was reversed when
  it couldn't stay on the line. If the car wasn't back on the line yet when
  it went on, the edge has a small step there. Look at those places in the
  plot.
- **track width**: should fit the circuit (racing circuits are mostly
  10–20 m wide). Much too narrow can mean a wrong half width.
- **game** lines (LMU only): LMU reports its own edge, which is the white
  line. On the edge laps, the distance from the car's center to the game's
  edge should be the half width, with a narrow spread (±0.1–0.15 m means
  the tires stayed on the line). The game's edge points from all laps should
  lie within about 0.1 m of the driven edges.
- **other laps**: every other lap of the same track in the input, where the
  outer tire went beyond a line. That happens on curbs and off-track
  moments; around 10–15 % of samples beyond 0.3 m is normal for fast laps.
  High values on every lap point to a wrong half width.
- **plot**: the left edge in red, the right edge in blue, the other laps in
  gray and the game's edge points (LMU) in green. Zoom into the turns: the
  gray laps should touch the lines at the apexes and the exits.

## 5. Add another game's version of a layout

When another game has the same layout, one edge lap in that game is enough.
`align` finds the rotation and shift that put the layout onto the lap you
drove, and writes them to `games.json` for that game's track. Start lines
may be in different places in the two games; that doesn't matter.

1. Drive a full lap with the tires on one of the lines (left or right),
   as in section 1. A lap on the other line as well makes the check
   stronger, but isn't needed.
2. Find its lap number with `laps`.
3. Align:

```sh
cargo run --release -p sy-track-edges -- align telemetry_examples/F125/f1_25-….syraw \
  --layout silverstone-gp --left 1 --half-width 0.95 --svg silverstone-f1.svg
```

The options are those of `build`, except that `--left` and `--right` are
each optional (give at least one). If the game's track already has an entry,
it's replaced.

```text
F1 25 · Silverstone · McLaren (F1 26)
layout: silverstone-gp · Silverstone Grand Prix Circuit (driven in lmu)
fit: layout turned by 0.790° and moved by -44.4 / -14.8 m
fit: driven left line to the layout: median 0.10 m, 10–90 % 0.02 … 0.23 m, max 0.43 m; largest: 0.43 m at 5568 m, 0.39 m at 132 m, 0.36 m at 899 m
track width: median 14.77 m, 10–90 % 12.18 … 15.18 m
other laps: outer tire more than 0.3 m beyond a line in 6.4 % of samples, more than 2 m in 0.6 % (…)
```

- **fit**: how far the driven line is from the layout after the alignment,
  and the three places (meters after this game's line) where it's
  furthest. Around 0.1 m median is as good as driving gets. If the median is
  over 0.3 m or 90 % over 0.6 m, the tool prints a warning: the layouts may
  differ, or the tires weren't on the line. Check those places in the plot.
  A layout that really differs gets its own id and is built with `build`.
- The remaining lines are those of `build`, with the layout moved into this
  game's coordinates. "Other laps" counts every lap except the given edge
  laps, so an edge lap on the other side lowers the share.

Measured at Silverstone between LMU and F1 25: the transforms from the left
lap only, the right lap only and both agreed within 0.1 m. The side that
wasn't driven matched the edge driven in F1 within 0.07–0.10 m (median,
max 0.5 m). The other way round, F1's edges aligned into LMU with one LMU
lap were 0.11 m from LMU's own edge points (median, 90 % within 0.28 m).

## 6. Look at a layout

`view` starts a page on this computer (http://127.0.0.1:8642/, `--port` to
change it) with a layout and, optionally, recordings of the same track:

```sh
cargo run --release -p sy-track-edges -- view telemetry_examples/F125/f1_25-….syraw \
  --layout silverstone-gp --half-width 0.95
```

Without recordings it shows the layout in its own coordinates. With
recordings, the layout is moved into their game's coordinates with that
game's entry in `games.json` (so `align` must have run for it), and the page
shows:

- the track surface and the edges
- the laps: edge laps dashed, out-laps and incomplete laps hidden at first.
  Lap numbers start again in a new session, so with several sessions each
  lap is shown with its session (`S1 · Lap 3`)
- where a wheel went from the tarmac onto a curb (yellow) or off the track
  (red), from the games' surface data. `--half-width` is the half width of
  the car in the recordings (default 1 m) and puts the dots at the wheels
- the game's own edge points (LMU)
- places to look at, also printed when the page starts:
  - **laps beyond the edge**: at least half of the laps (and at least 2)
    have the car's center more than 0.5 m beyond an edge at the same place.
    "With wheels on a curb there" means the drivers used a curb: usually the
    edge is right
  - **curb inside the edge**: a curb touched more than 1 m inside the track
    in at least 2 laps: the edge may be too far out
  - **the game's edge away** (LMU): the game's edge points within 15 m are
    more than 0.5 m from the layout (median) in at least half of the laps
  - **gaps** in an edge: more than three times the point spacing

Drag to move, scroll to zoom; a place in the list zooms to it. The bottom
left shows the pointer's coordinates and its distance from the nearest
edge.

**Background image**: an image file can be shown under the track for
reference (opacity adjustable). *Place by 2 points*: click a point on the
image, then the same point on the track, then a second pair far from the
first; the tool works out the scale, rotation and position. *Move image*
drags it; the four fields set the values directly. The image stays in the
browser and is never uploaded or saved; its placement is remembered in the
browser per layout, game track and file name. The track data must still
come from the recordings: the image is for checking, not for tracing.

## 7. Turns

`turns` finds a layout's turns and the sector of each turn, and writes them
into the layout file:

```sh
cargo run --release -p sy-track-edges -- turns \
  telemetry_examples/LMU/lmu-….syraw telemetry_examples/F125/f1_25-….syraw \
  --layout silverstone-gp
```

```text
17 turns from 9 hot laps:
     along  id               name                  dir    radius  sector starts
     284 m  turn-01                                right    52 m  115 m before the apex (8 of 9 laps braked or lifted)
     472 m  turn-02                                left    125 m  35 m before the apex (1 of 9 laps braked or lifted)
     …
    2454 m  turn-07                                right   142 m  173 m before the apex (no lap braked or lifted: flat out)
```

- **The turns** come from the layout's geometry: the curvature of the center
  line between the edges, with the thresholds of the app's turn analysis
  (a radius below 250 m somewhere, extending while below 500 m, at least
  15 m long; bends in the same direction less than 30 m apart are one
  turn). The geometry is the same for every car, so a kink taken flat out
  is a turn too.
- **A turn's sector** starts 10 m before the earliest braking or lift for
  it, and not before the apex of the turn before; it ends where the next
  sector starts, so the sectors cover the whole lap. Braking and lifting are
  measured as in the app's turn analysis, on the hot laps of the
  recordings: full laps within 90 % of the fastest lap's average speed. Per
  recording (one car), the 75th percentile of its laps counts, so one stray
  lap doesn't decide; over the recordings, the earliest. Give recordings of
  the slowest cars that will be compared, so the sectors start before their
  braking too. Recordings of every game mapped to the layout can be given
  together.
- **Ids and names**: a new turn gets the id `turn-NN` (its order from the
  layout's start line) and an empty name. Enter the official names in the
  turn editor (section 8), and change the id to something lasting if you
  like (e.g. `copse`): ids must stay the same once in use. Running `turns`
  again keeps the id and name of every turn found again (apex within 30 m)
  and lists the turns not found anymore.
- **Edited by hand**: turns set in the turn editor stay as they are, a
  sector start set there too, and a detected turn deleted there isn't added
  again (see section 8). A detected turn whose apex lies inside a turn set
  by hand is left out.
- **Turn numbers** (T1, T2, …) aren't stored: they count from a lap's start
  line, which differs between games, and are worked out when a lap is
  shown. `view` shows the turns numbered from its recordings' start line,
  with the sector starts as dashed lines across the track.

## 8. Edit the turns

The official turn list is a convention, so the detected turns need
corrections: two bends that count as one turn, or one bend that counts as
two (The Loop and Aintree at Silverstone). `view` has a turn editor for
that. Start it with recordings of the track, so the sector starts of new
turns come from their braking:

```sh
cargo run --release -p sy-track-edges -- view telemetry_examples/LMU/lmu-….syraw \
  --layout silverstone-gp
```

Click *Edit turns* under *Turns*. Each turn shows its stretch along the
track, a dot at its apex and a square on its sector start line. Blue turns
were found by `turns`, amber ones were set by hand; a solid line is a
sector start set by hand.

- **Add**: click on the track. Inside an existing turn, that turn is split:
  the two share the stretch between their apexes, divided at its straightest
  point.
- **Move**: drag a turn's dot along the track (not past its neighbors). Its
  stretch is worked out again from the bend when saving.
- **Sector start**: drag the square, between the apex before and this one.
- **Delete**: select a turn (click its dot) and press Del, or ✕ in the list.
- **Merge**: ⤓ in the list merges a turn with the next one; the tighter
  apex stays.
- **Id, name, direction**: in the list. Ids are lower-case letters, digits
  and dashes, each used once.

*Save* writes the turns into the layout file (Discard goes back to the last
saved state). New and moved turns get their sector start from the braking
in the viewer's recordings, as `turns` does; without recordings, 10 m before
the turn. A turn added, moved, split, merged or turned the other way is
marked as set by hand; a new id or name alone doesn't change that.

The page saves only through the tool on 127.0.0.1: the tool accepts
nothing from other web pages (only JSON from its own page, only for its own
address).

## 9. A variant of a layout

Some tracks have layouts that differ on a few stretches only, like Monza's
Curva Grande layout, which leaves out the first chicane, or Le Mans with
the Mulsanne chicanes left out. For such a variant only those stretches
have to be driven: `patch` copies a layout and replaces the stretches of
each edge with the driven ones.

1. Drive the stretches that differ with the left tires on the left line,
   and once with the right tires on the right line, as in section 1. Start
   on the line at least 30 m before each stretch and stay on it at least
   30 m after. The rest of the lap doesn't matter: an out-lap or an
   unfinished lap is fine.
2. Find the laps with `laps`.
3. Patch:

```sh
cargo run --release -p sy-track-edges -- patch telemetry_examples/LMU/lmu-….syraw \
  --from monza-gp --layout monza-curva-grande \
  --name "Autodromo Nazionale di Monza (Curva Grande)" \
  --left 0 --right 1 --half-width 1.0 --svg check.svg
```

```text
left edge: 1 place: 1 at 927 m (up to 34.4 m away)
right edge: 1 place: 1 at 925 m (up to 36.5 m away)
left edge, place 1: 263 m of monza-gp replaced by 224 m driven (up to 34.4 m away from it)
right edge, place 1: 259 m of monza-gp replaced by 220 m driven (up to 36.5 m away from it)
…
turns: 9 of 11 taken over; not on this layout: turn-01 Prima Variante, turn-02 Prima Variante
```

On each edge, a place to patch is where the driven line leaves the layout's
line by more than 3 m, between points where it is on the layout's line
(within 0.5 m) for at least 30 m. The tool numbers the places on each edge
in the layout's order from its start line and lists them:

```text
left edge: 4 places: 1 at 4057 m (up to 46.8 m away), 2 at 6013 m (up to 53.8 m away), 3 at 8786 m (up to 6.7 m away), 4 at 10284 m (up to 7.4 m away)
right edge: 2 places: 1 at 4016 m (up to 51.9 m away), 2 at 5996 m (up to 49.2 m away)
```

If an edge has exactly one place, that one is patched. If it has more, the
tool stops, and with `--svg` it writes the plot of the old layout with
the places marked: each place number in its own color, with a ring and its
number, and the driven stretch drawn thick. Where the two edges' places with
the same number are apart, they get separate marks (`left 3`). Then choose
the places with:

| Option | Meaning |
|---|---|
| `--places 1,2` | the places to patch on both edges |
| `--left-places 1,2,4`, `--right-places 1,2` | per edge, where the edges have different places (e.g. a stretch where one lap drifted off the line). Both override `--places` for their edge |

Places that aren't chosen keep the old layout's edge, so a place where a lap
only drifted off the line is simply left out. In the plot of the new layout,
the chosen places are drawn solid and the others dashed. The tool stops if
there is no place on an edge, a chosen place doesn't exist, or two chosen
places are too close together for both joins.

The joins aren't right where the lines part: the layout's edge
often bends off a few meters earlier, and the driven line comes back slowly.
Each join goes where the two lines are within 0.1 m of each other, at least
5 m away from the place (or where they are closest), and blends from one
into the other over 10 m. Outside the chosen places, the new layout's points
are the old layout's. The recording has to be from the game the layout was driven in,
because the layout is in that game's coordinates.

The new layout gets the turns of the old one whose apex is on it (within
3 m of its center line); positions in a replaced stretch are moved onto
the new center line. The sector starts are the old layout's: run `turns`
with recordings of the variant to work them out for it. A turn whose
approach is the same as on the old layout can keep its sector start. The
game's track gets the new layout in `games.json`, like after `build`. The
other checks are those of `build`; the "car centre to the game's edge"
lines cover the whole of each lap, not only the stretch driven on a line.

## Data format

### `layouts/<id>.json`

```json
{
  "format": 1,
  "id": "silverstone-gp",
  "name": "Silverstone Grand Prix Circuit",
  "plane": "pos_x/pos_y of the source game, meters",
  "spacing_m": 1.0,
  "source": {
    "method": "driven, tires on the white line",
    "game": "lmu",
    "track_key": "lmu:silverstone_grand_prix_circuit_wec:5869",
    "track_name": "Silverstone Grand Prix Circuit - WEC (5.87 km)",
    "car": "BMW M4 LMGT3",
    "half_width_m": 1.0,
    "date": "2026-11-17",
    "files": ["lmu-….syraw"],
    "left_lap": { "session": 0, "lap": 1 },
    "right_lap": { "session": 0, "lap": 3 }
  },
  "turns": [
    {
      "id": "turn-01",
      "name": "",
      "direction": "right",
      "start": [x, y],
      "apex": [x, y],
      "end": [x, y],
      "sector_start": [x, y],
      "min_radius_m": 52.0
    },
    {
      "id": "turn-18",
      "name": "Aintree",
      …,
      "manual": true,
      "sector_manual": true
    },
    …
  ],
  "turns_removed": [[x, y]],
  "left": [
    [-342.01, -215.03],
    …
  ],
  "right": [ … ]
}
```

`left` and `right` are seen in the direction of travel. They start at the
source game's start/finish line and run in the direction of travel. The
points are in centimeter steps, one per line. `date` is the day the session
started (UTC).

A layout made with `patch` has `base_layout` (the layout it was copied
from), `replaced_m` (the meters replaced on each edge, all places together)
and `places` (the numbers of the places patched on each edge) in `source`;
the car, laps and files there are those of the stretches driven.

`turns` are in the order of the layout from its start line. Their positions
are points on the center line, in the layout's coordinates like the edges:
where the turn starts and ends, its apex (the tightest point) and where its
sector starts (the sector ends at the next turn's `sector_start`).
`min_radius_m` is the radius at the apex. `manual` marks a turn set by
hand and `sector_manual` a sector start set by hand (both only when true);
`turns_removed` (only when not empty) has the apexes of detected turns
deleted by hand. `build --replace` removes the turns, because the new edges
may be in another game's coordinates: run `turns` again.

### `games.json`

One entry per game track key, sorted:

```json
{
  "f1_25:7": {
    "layout": "silverstone-gp",
    "rotation_deg": 0.7901,
    "shift_m": [-44.41, -14.75],
    "fit": { "median_m": 0.08, "p90_m": 0.21 },
    "source": { "method": "aligned with driven lines", "game": "f1_25", … }
  },
  "lmu:silverstone_grand_prix_circuit_wec:5869": {
    "layout": "silverstone-gp",
    "rotation_deg": 0.0,
    "shift_m": [0.0, 0.0],
    "fit": null,
    "source": { "method": "driven, tires on the white line", "game": "lmu", … }
  }
}
```

A layout point `(x, y)` is in the game's coordinates at:

```text
a = rotation_deg (counter-clockwise, around the origin)
x' = x·cos a − y·sin a + shift_m[0]
y' = x·sin a + y·cos a + shift_m[1]
```

No scaling: at Silverstone, a fit with scaling allowed gave 0.9998.
`fit` is how well the driven lines matched the layout: the median and the
90th percentile of the distances (null for the game the layout was driven
in). `source` has the same fields as in a layout; a lap that wasn't used is
`null`.

## How it works

1. The `.syraw` files are replayed through the app's own decoder and lap
   recorder, so the positions are exactly those of the compare map
   (`pos_x`/`pos_y`, seen from above and unmirrored: checked for F1 25 in
   its decoder, and for LMU by the game's own edges matching the driven
   ones on the correct side).
2. Each edge lap is resampled every 0.25 m. The direction of travel is
   taken over ±1.5 m, and every point is moved sideways by the half width:
   to the left on the left lap, to the right on the right lap. Samples
   below 1 m/s and in reverse gear are left out: reversing points the
   direction of travel backwards and would move the points to the other
   side. Each stretch driven forward is moved on its own; where a stretch
   after reversing starts, the edge before it is cut back to that point
   (by at most 30 m).
3. The moved lines are resampled at `--spacing`.
4. `align` (no scaling, no mirroring): it puts the centers of the driven
   and layout lines on top of each other and tries every whole degree of
   rotation. Then it repeatedly pairs each driven point (every 2 m) with
   the nearest point of the layout's line on the same side, drops the worst
   5 % of pairs and solves for the best rotation and shift. This needs full
   laps: the first step assumes both lines cover the whole track.
5. For LMU, the tool also reads the scoring data's `path_lateral` (the car's
   distance from the game's "center" path, + = right) and `track_edge` (the
   edge on the car's side, measured from the same path). Their difference is
   the distance from the car to the edge, which gives the game's edge
   points.

## Known gaps

- **iRacing**: live positions are dead-reckoned from speed and heading and
  drift over a lap, so edges built from them aren't usable. `.ibt` files
  have GPS positions, but the tool only reads `.syraw` files.
- **F1 25 and iRacing** don't report their own edges, so for them the only
  checks are the "other laps" line and the plot.
- `align` needs a full edge lap. Pieces of a lap aren't enough for the
  first step, and in a test two 300 m pieces were fitted 1–10 m off.
- `align` has been checked at Silverstone only (LMU and F1 25). A game
  whose version of a track isn't laser-scanned may differ in shape. The fit
  line and its warning show that.
- `turns` merges bends in the same direction less than 30 m apart, as the
  app's turn analysis does; where the official turn list counts them as
  two, split them in the turn editor.
- A turn's start and end can't be moved directly in the turn editor: they
  follow the bend, the neighbors and splits.
- `align` only matches layouts driven in the same direction. A reversed
  layout stops with "runs the other way round".
