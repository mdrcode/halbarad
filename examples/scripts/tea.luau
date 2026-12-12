-- A very important tea timer.
local brewing = false

echo("🍵 tea.luau loaded. Type `tea` to start a cup.")

alias_literal("tea", function()
    if brewing then
        echo("🍵 The kettle is already on.")
        return
    end
    brewing = true
    echo("🍵 Tea started. Back in 3 minutes.")
    after(180000, function()
        brewing = false
        echo("🍵 Your tea is ready. Mind the steam.")
    end)
end)
