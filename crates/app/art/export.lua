-- Writes ui/art/*.png from the sprites in this folder. Run from the root of the repository:
-- Aseprite --batch --script-param app=crates/app --script crates/app/art/export.lua

-- Image pixels per art pixel: `Art.density` in ui/theme.slint.
-- The software renderer steps through an image in 1/256ths of a pixel, rounded down, so drawing at 3, 5, 6 or 7
-- physical pixels per art pixel lands just short of an art pixel's edge and makes the first one too wide and the
-- last one too narrow. With several pixels per art pixel, moving the edges by BIAS absorbs that error.
local DENSITY, BIAS = 12, 1

-- The art pixel that image pixel `at` shows. The edges in `fixed` stay where they are.
local function source(at, size, fixed)
  local pixel = math.min((at + BIAS) // DENSITY, size - 1)
  if fixed[pixel] and at < pixel * DENSITY then
    pixel = pixel - 1
  end
  return pixel
end

local function enlarge(image, center)
  local across, down = {}, {}
  if center then
    -- The middle of a frame is stretched, which would turn a moved edge into a band.
    across = { [center.x] = true, [center.x + center.width] = true }
    down = { [center.y] = true, [center.y + center.height] = true }
  end
  local out = Image(image.width * DENSITY, image.height * DENSITY, ColorMode.RGB)
  for pixel in out:pixels() do
    pixel(image:getPixel(source(pixel.x, image.width, across), source(pixel.y, image.height, down)))
  end
  return out
end

local app_dir = assert(app.params.app, "pass --script-param app=crates/app")
local art, out = app.fs.joinPath(app_dir, "art"), app.fs.joinPath(app_dir, "ui", "art")
for _, file in ipairs(app.fs.listFiles(art)) do
  if app.fs.fileExtension(file) == "aseprite" then
    local sprite = assert(app.open(app.fs.joinPath(art, file)))
    local name = app.fs.fileTitle(file)
    local image = Image(sprite.width, sprite.height, ColorMode.RGB)
    image:drawSprite(sprite, 1)
    if name ~= "landscape" then
      image = enlarge(image, sprite.slices[1] and sprite.slices[1].center)
    end
    image:saveAs(app.fs.joinPath(out, name .. ".png"))
    print(name, image.width, image.height)
    sprite:close()
  end
end
