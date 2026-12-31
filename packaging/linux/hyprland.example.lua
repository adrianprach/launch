-- Launch for Hyprland 0.57+ (Lua config). Paste this into ~/.config/hypr/hyprland.lua, or into
-- the module that holds your key bindings.

-- The installer puts the full path here: Hyprland's PATH usually lacks ~/.local/bin.
local launch = "launch"

hl.bind("ALT + SPACE", hl.dsp.exec_cmd(launch .. " --toggle"), { description = "Launch" })
hl.bind("ALT + SHIFT + V", hl.dsp.exec_cmd(launch .. " --clipboard"), { description = "Launch: clipboard history" })
hl.bind("ALT + SHIFT + S", hl.dsp.exec_cmd(launch .. " --snippets"), { description = "Launch: snippets" })
hl.bind("ALT + SHIFT + P", hl.dsp.exec_cmd(launch .. " --panel"), { description = "Launch: panel" })

-- Start with the session.
hl.on("hyprland.start", function()
    hl.exec_cmd(launch)
end)

-- The launcher draws its own rounded panel: float it centred, without Hyprland's border, shadow
-- or animation. The title keeps Launch's Settings and Notes windows out of the rule.
hl.window_rule({
    name = "launch-panel",
    match = { class = "^dev\\.launch\\.app$", title = "^Launch$" },
    float = true,
    center = true,
    pin = true,
    border_size = 0,
    rounding = 0,
    no_shadow = true,
    no_anim = true,
})
