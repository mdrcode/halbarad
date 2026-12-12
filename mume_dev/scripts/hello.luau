-- A tiny welcome mat.
echo("✨ hello.luau loaded. Type `hi` for a greeting.")

local greetings = {
    "May your packets be swift and your prompts be short.",
    "The void says hello back.",
    "You look surprisingly prepared for an adventure.",
    "Remember: look, then loot, then run.",
}

trigger([[^You have entered (.+)\.$]], function(matches)
    echo("🌿 Welcome to " .. matches[1] .. ".")
end)

alias_literal("hi", function()
    echo("👋 " .. greetings[math.random(#greetings)])
end)

after(750, function()
    echo("✨ (hello.luau is awake.)")
end)
