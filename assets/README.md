# DevBench brand

Two circles overlap: the host and the guest. The overlap is where you work.

| File                                           | Use                                                     |
| ---------------------------------------------- | ------------------------------------------------------- |
| `brand/app-icon.svg`                           | App icon source for releases                            |
| `brand/app-icon-dev.svg`                       | App icon source for development runs and nightly builds |
| `brand/logo.svg`                               | Symbol in colour, transparent background                |
| `brand/logo-black.svg`, `brand/logo-white.svg` | One-colour versions (the overlap is cut out)            |
| `prod/`, `dev/`                                | Rendered icons, do not edit by hand                     |

After changing an SVG, run `pnpm icons:export`. CI runs `pnpm icons:check`.

| Colour    | Hex       | Role                           |
| --------- | --------- | ------------------------------ |
| Blue      | `#2457e6` | host circle, primary accent    |
| Turquoise | `#2dd4bf` | guest circle, secondary accent |
| Navy      | `#0f1b3d` | overlap, dark text             |
| Paper     | `#f2f1ec` | icon background, light surface |
