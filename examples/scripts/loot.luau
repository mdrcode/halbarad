-- A tiny loot ledger.
local items = {}
local total = 0

echo("🎒 loot.luau loaded. Loot something, then type `lootlog`.")

trigger([[^You (?:get|receive|pick up) (.+)\.$]], function(matches)
    local item = matches[1]
    if item:lower():find("experience", 1, true) then
        return
    end
    total = total + 1
    items[item] = (items[item] or 0) + 1
    echo("🎒 +1 " .. item .. " (" .. tostring(total) .. " total)")
end)

alias_literal("lootlog", function()
    if total == 0 then
        echo("🎒 Your pockets are empty. For now.")
        return
    end
    echo("🎒 Loot ledger (" .. tostring(total) .. " items):")
    for item, count in pairs(items) do
        echo("  " .. item .. " ×" .. tostring(count))
    end
end)
