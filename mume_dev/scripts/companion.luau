-- Mochi, a pocket critter.
local pet = { name = "Mochi", hunger = 2 }

echo("🐾 " .. pet.name .. " the pocket critter has joined you. Try `pet` or `feed`.")

alias_literal("pet", function()
    pet.hunger = math.max(0, pet.hunger - 1)
    echo("🐾 You pet " .. pet.name .. ". It makes a tiny happy chirp.")
end)

alias_literal("feed", function()
    pet.hunger = pet.hunger + 1
    echo("🍪 " .. pet.name .. " munches the snack. Hunger: " .. tostring(pet.hunger) .. ".")
end)

every(120000, function()
    pet.hunger = pet.hunger + 1
    if pet.hunger == 5 then
        echo("🐾 " .. pet.name .. " stares at your snack pouch with great purpose.")
    end
end)

trigger([[^You (?:get|receive|pick up) (.+)\.$]], function(matches)
    local item = matches[1]
    if item:lower():find("experience", 1, true) then
        return
    end
    echo("🐾 " .. pet.name .. " inspects: " .. item .. ".")
end)
