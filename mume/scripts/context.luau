-- MUME character identity provider for durable user context.
--
-- Durable state lives in mume_context_state so a single-script reload can
-- republish or clear the active character. A fresh VM resets script globals;
-- the supervisor clears the context on VM reset and the next login/GMCP signal
-- publishes the new identity.

local STATE_VERSION = 1

local state = mume_context_state
local fresh = type(state) ~= "table" or state.version ~= STATE_VERSION
if fresh then
    state = {
        version = STATE_VERSION,
        name = "",
    }
    mume_context_state = state
end
state.name = type(state.name) == "string" and state.name or ""

local function trim(value)
    if type(value) ~= "string" then
        return ""
    end
    return string.match(value, "^%s*(.-)%s*$") or ""
end

local function publish(name)
    if type(context) ~= "table" then
        return
    end
    if name == "" then
        if type(context.clear_character) == "function" then
            context.clear_character()
        end
    elseif type(context.set_character) == "function" then
        context.set_character(name)
    end
end

local function set_name(name)
    name = trim(name)
    state.name = name
    publish(name)
end

local function clear_identity()
    set_name("")
end

publish(state.name)

if gmcp and gmcp.receive then
    gmcp.receive("Char.Name", function(data, raw)
        if raw == "" then
            clear_identity()
            return
        end
        if type(data) ~= "table" then
            return
        end
        local value = data.name
        if type(value) ~= "string" then
            value = data.fullname
        end
        if type(value) == "string" then
            set_name(value)
        else
            clear_identity()
        end
    end)
    gmcp.receive("Core.Goodbye", function()
        clear_identity()
    end)
end

script_banner("MUME character context")
