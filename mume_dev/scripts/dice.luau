-- Pocket dice.
script_banner("Type `roll` or `roll 2d6`")
local function roll_many(count, sides)
    local rolls = {}
    local total = 0
    for i = 1, count do
        local value = math.random(sides)
        rolls[#rolls + 1] = tostring(value)
        total = total + value
    end
    echo("🎲 " .. table.concat(rolls, " + ") .. " = " .. tostring(total))
end

alias([[^roll$]], function()
    roll_many(1, 20)
end)

alias([[^roll\s+(\d*)d(\d+)$]], function(matches)
    local count = tonumber(matches[1])
    if count == nil or count < 1 then
        count = 1
    end
    count = math.min(count, 20)
    local sides = math.max(2, math.min(tonumber(matches[2]), 100))
    roll_many(count, sides)
end)
