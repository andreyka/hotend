# Hotend website

[hotend.dev](https://hotend.dev/) is a static site. The complete deployment directory is
[public/](public/), including its headers, local fonts, licenses, 3D viewer and downloads.
Changes to this repository do not by themselves publish a website or an installer.

## Preview and check

Run these commands from this directory. The browser checks use the Playwright installation
from the desktop project. Use a second terminal for them while the local server runs.

```sh
python3 -m http.server 8080 --bind 127.0.0.1 --directory public
```

```sh
export NODE_PATH="$PWD/../apps/desktop/node_modules"
node check.cjs http://127.0.0.1:8080
node interactions.cjs http://127.0.0.1:8080
```

Use `python3 edge.py https://hotend.dev/` after publishing to compare the deployed
files and HTTP headers. When changing the installer, update the release link,
setup guide, filename, size and SHA-256 in the page and the checks together.

## Model assets

The [bearing mount](public/assets/bearing.py) and its [STEP export](public/assets/bearing-mount.step)
are the source of the illustrated example. The part has not been physically tested.
The desktop tour shows a different project with a simulated printer and slicer.

The studio scripts regenerate the illustration. They are optional for deployment.
Use Hotend's Python environment for CAD and Blender with Cycles for rendering.
Rendering at this resolution writes the two WebP files into the public directory.
If the camera changes, update the camera data in studio/test.json to match the render.

```sh
../python/.venv/bin/python studio/cad.py
../python/.venv/bin/python studio/illustrate.py
blender --background --python studio/render.py -- solid 1800
blender --background --python studio/render.py -- section 1800
```

## Benchmark results

[The public results](public/benchmarks/index.html) separate the 0.1.1 paid run from
local CAD trials. The downloadable [results file](public/benchmarks/results.json)
contains criterion outcomes and estimated cost. Null means a criterion did not apply.
Use the versioned protocol recorded on the page for future comparisons.

When updating results, verify the exported files against their [manifest](public/benchmarks/baseline-step/index.json)
and keep provider histories, project identifiers, local paths and machine toolpaths out
of the public directory. Run the gallery checks on a local server or a Pages preview.

```sh
node benchmarks.cjs http://127.0.0.1:8080
```
