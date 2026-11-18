# Track edges

`track-edges` builds the edge lines of a track (the white lines) from two
laps you drive yourself: one with the left tyres on the left line, one with
the right tyres on the right line. The result is a JSON file with both lines
in the same coordinates as the positions on the compare map.

No game sends its track edges in a form we can ship, and open data doesn't
fit the games well enough. TUM's racetrack database, aligned to recorded
laps, was 0.7–2.6 m off LMU's own edges (median) and up to 5 m in chicanes.
Driven edges at Silverstone in LMU were 0.05 m off (median, 90 % within
0.18 m).

## 1. Record the edge laps

1. In Stintory, turn on *Settings → Advanced → Keep raw recordings*.
2. Start a practice session, alone on track if you can. Don't use
   flashbacks or rewinds on the edge laps.
3. Drive:
   - the out-lap as usual,
   - **left lap**: the outer edge of the left tyres on the left white line,
   - a normal lap (you can't switch sides at the start line),
   - **right lap**: the outer edge of the right tyres on the right white
     line.
4. Drive slowly and steadily (40–80 km/h), also through the corners. The
   car shouldn't slide: the tool assumes it points where it goes.
5. Use a camera where you can see the tyres and the line (chase cam). Stay on
   the white line where kerbs are outside it. Where there is no line (pit
   entry and exit), follow the edge of the asphalt.
6. If you drift off the line, steer back and keep going. Note roughly
   where.
7. Note the car. You need its half width (see below).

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

## 3. Build the edges

```sh
cargo run --release -p sy-track-edges -- build telemetry_examples/LMU/lmu-….syraw \
  --left 1 --right 3 --half-width 1.0 \
  --out silverstone.json --svg silverstone.svg
```

| Option | Meaning |
|---|---|
| `--left`, `--right` | the edge laps (first column of `laps`) |
| `--half-width` | metres from the car's centre to the outer edge of its tyres |
| `--out` | the edge file (JSON) |
| `--svg` | a check plot: open it in a browser and zoom in |
| `--spacing` | metres between the points of the edge lines (default 1) |

If the tool says the left lap runs to the right of the right lap, the two lap
numbers are swapped.

### Half widths

| Car | Half width | Source |
|---|---|---|
| BMW M4 LMGT3 (LMU) | 1.0 m | measured: LMU put its edge 1.00 m from the car's centre with the tyres on the line |
| F1 car, 2025 (F1 25) | 1.0 m | 2.0 m maximum width by the regulations, at the tyres |
| F1 car, 2026 (F1 25 Season Pack) | 0.95 m | 1.9 m maximum width by the 2026 regulations |

For another car, use half its width across the outer edges of the tyres.

## 4. Check the result

The tool prints a report. From the Silverstone edges in LMU:

```text
Le Mans Ultimate · Silverstone Grand Prix Circuit - WEC (5.87 km) · BMW M4 LMGT3
edges: left 5932 m, right 5839 m (5933 + 5840 points, 1 m apart)
open ends at the line: left 1.0 m, right 1.0 m (…)
track width: median 14.77 m, 10–90 % 12.17 … 15.19 m
game: left lap, car centre to the game's edge: median 1.00 m, 10–90 % 0.90 … 1.12 m (…)
game: right lap, car centre to the game's edge: median 1.00 m, 10–90 % 0.88 … 1.11 m (…)
game: its edge points (all laps) to the driven edges: median 0.05 m, 10–90 % 0.01 … 0.18 m, 1 % over 0.5 m (12736 points)
other laps: outer tyre more than 0.3 m beyond a line in 13.0 % of samples, more than 2 m in 1.8 % (…)
```

- **open ends**: about the point spacing. More than a few metres means a
  lap stopped short of the line, and that piece of edge is missing.
- **track width**: should fit the circuit (racing circuits are mostly
  10–20 m wide). Much too narrow can mean a wrong half width.
- **game** lines (LMU only): LMU reports its own edge, which is the white
  line. On the edge laps, the distance from the car's centre to the game's
  edge should be the half width, with a narrow spread (±0.1–0.15 m means
  the tyres stayed on the line). The game's edge points from all laps should
  lie within about 0.1 m of the driven edges.
- **other laps**: every other lap of the same track in the input, where the
  outer tyre went beyond a line. That happens on kerbs and off-track
  moments; around 10–15 % of samples beyond 0.3 m is normal for fast laps.
  High values on every lap point to a wrong half width.
- **plot**: the left edge in red, the right edge in blue, the other laps in
  grey and the game's edge points (LMU) in green. Zoom into the corners: the
  grey laps should touch the lines at the apexes and the exits.

## Output format

```json
{
  "format": 1,
  "game": "lmu",
  "track_key": "lmu:silverstone_grand_prix_circuit_wec:5869",
  "track_name": "Silverstone Grand Prix Circuit - WEC (5.87 km)",
  "plane": "pos_x/pos_y, metres",
  "spacing_m": 1.0,
  "source": {
    "method": "driven, tyres on the white line",
    "car": "BMW M4 LMGT3",
    "half_width_m": 1.0,
    "files": ["lmu-….syraw"],
    "left_lap": { "session": 0, "lap": 1 },
    "right_lap": { "session": 0, "lap": 3 }
  },
  "left": [[x, y], …],
  "right": [[x, y], …]
}
```

`left` and `right` are seen in the direction of travel. They start at the
start/finish line and run in the direction of travel. Coordinates are in
centimetre steps.

## How it works

1. The `.syraw` files are replayed through the app's own decoder and lap
   recorder, so the positions are exactly those of the compare map
   (`pos_x`/`pos_y`, seen from above and unmirrored: checked for F1 25 in
   its decoder, and for LMU by the game's own edges matching the driven
   ones on the correct side).
2. Each edge lap is resampled every 0.25 m. The direction of travel is
   taken over ±1.5 m, and every point is moved sideways by the half width:
   to the left on the left lap, to the right on the right lap.
3. The moved lines are resampled at `--spacing`.
4. For LMU, the tool also reads the scoring data's `path_lateral` (the car's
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
- Edges built in one game can't be used for another game's version of the
  same track.
- The app doesn't show the edges yet.
