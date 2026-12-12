-- A heartbeat for GMCP Char.Vitals.
echo("💓 vitals.luau loaded. Waiting for Char.Vitals.")

if gmcp and gmcp.register then
    gmcp.register("Char.Vitals")
end

if gmcp and gmcp.on_ready then
    gmcp.on_ready(function()
        echo("💓 GMCP is ready; vitals are listening.")
    end)
end

if gmcp and gmcp.receive then
    gmcp.receive("Char.Vitals", function(data)
        if not data or data.hp == nil then
            return
        end
        local hp = tonumber(data.hp) or 0
        local max = tonumber(data.maxhp or data.max_hp or data.max) or hp
        max = math.max(1, max)
        local filled = math.max(0, math.min(10, math.floor(hp / max * 10)))
        echo("💓 " .. string.rep("♥", filled) .. string.rep("♡", 10 - filled)
            .. " " .. tostring(hp) .. "/" .. tostring(max))
    end)
end
