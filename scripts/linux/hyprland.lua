-- Minimal Hyprland (0.57+, Lua config) for testing Launch in the UTM VM.

hl.monitor({ output = "", mode = "preferred", position = "auto", scale = 1 })

hl.env("XCURSOR_THEME", "Adwaita")
hl.env("XCURSOR_SIZE", "24")


hl.config({
    general = { gaps_in = 4, gaps_out = 8, border_size = 2, layout = "dwindle" },
    decoration = { rounding = 8, blur = { enabled = false }, shadow = { enabled = false } },
    animations = { enabled = false },
    -- virtio-gpu has no usable hardware cursor plane.
    cursor = { no_hardware_cursors = true },
    misc = { disable_hyprland_logo = true, disable_splash_rendering = true },
    ecosystem = { no_update_news = true, no_donation_nag = true },
    input = { kb_layout = "us" },
})

local mainMod = "SUPER"
hl.bind(mainMod .. " + RETURN", hl.dsp.exec_cmd("foot"))
hl.bind(mainMod .. " + Q", hl.dsp.window.close())
hl.bind(mainMod .. " + V", hl.dsp.window.float({ action = "toggle" }))

-- Launch: keys run `launch --toggle`, which hands off to the running instance over a Unix
-- socket. Alt+Space because the Mac host keeps Cmd+Space for itself.
hl.bind("ALT + SPACE", hl.dsp.exec_cmd("launch --toggle"))
hl.bind("ALT + SHIFT + V", hl.dsp.exec_cmd("launch --clipboard"))
hl.bind("ALT + SHIFT + S", hl.dsp.exec_cmd("launch --snippets"))

-- The launcher draws its own rounded panel: float it centred on every workspace, without
-- Hyprland's border, shadow or open/close animation.
hl.window_rule({
    name = "launch-panel",
    match = { class = "dev.launch.app" },
    float = true,
    center = true,
    pin = true,
    border_size = 0,
    rounding = 0,
    no_shadow = true,
    no_anim = true,
})

hl.on("hyprland.start", function()
    hl.exec_cmd("foot")
end)
