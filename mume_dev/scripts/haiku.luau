-- A tiny haiku machine.
local haiku = {
    { "ancient server hums", "packets drift like autumn leaves", "the prompt waits for you" },
    { "moonlight on the map", "a thousand rooms hold their breath", "you type look again" },
    { "small boots on stone floors", "somewhere a goblin sneezes", "adventure begins" },
    { "tea cooling nearby", "the cursor blinks patiently", "one more room, you swear" },
}

echo("🍃 haiku.luau loaded. Type `haiku`.")

alias_literal("haiku", function()
    local verse = haiku[math.random(#haiku)]
    echo("🍃 " .. verse[1])
    echo("   " .. verse[2])
    echo("   " .. verse[3])
end)
