-- Publish the current MUME room id as an ambient context annotation.
--
-- MUME publishes the authoritative room number through GMCP Room.Info.id
-- when entering a room or looking at it. Room.Info arrives before the room
-- description text; the id is omitted when the room has none or cannot be
-- seen well enough. Each visible exit in Room.Info.exits also carries its
-- destination id.
--
-- While a room id is known, context annotations attach:
--   { kind = "mume.room_id", value = <room id> }
-- to committed server output and user input lines.
--
-- The annotation has no render payload and does not alter line text. A
-- Room.Info without an id clears the current id. Durable state lives in
-- mume_room_id_state so it survives /scripts reload; a fresh load seeds from
-- cached Room.Info. Core.Goodbye and transport disconnect clear it.

local STATE_VERSION = 1
local MAX_ROOM_ID = 2147483647
local ANNOTATION_KIND = "mume.room_id"

local state = mume_room_id_state
local fresh = type(state) ~= "table" or state.version ~= STATE_VERSION
if fresh then
    state = {
        version = STATE_VERSION,
        room_id = nil,
    }
    mume_room_id_state = state
end

local function valid_room_id(value)
    if type(value) ~= "number" then
        return nil
    end
    if value < 1 or value > MAX_ROOM_ID or value % 1 ~= 0 then
        return nil
    end
    return value
end

local function publish_room_id()
    if type(context) ~= "table" then
        return
    end
    if state.room_id == nil then
        if type(context.clear_annotation) == "function" then
            context.clear_annotation(ANNOTATION_KIND)
        end
        return
    end
    if type(context.annotate) == "function" then
        context.annotate({
            kind = ANNOTATION_KIND,
            value = state.room_id,
        })
    end
end

local function clear_room_id()
    state.room_id = nil
    publish_room_id()
end

if fresh and type(gmcp) == "table" and type(gmcp.Room) == "table" then
    local info = gmcp.Room.Info
    if type(info) == "table" then
        state.room_id = valid_room_id(info.id)
    end
end

if gmcp and gmcp.register then
    gmcp.register("Room.Info")
end

if gmcp and gmcp.receive then
    gmcp.receive("Room.Info", function(data)
        if type(data) ~= "table" then
            state.room_id = nil
        else
            state.room_id = valid_room_id(data.id)
        end
        publish_room_id()
    end)
    gmcp.receive("Core.Goodbye", clear_room_id)
end

if connection and connection.on_disconnect then
    connection.on_disconnect(clear_room_id)
end

publish_room_id()
script_banner("room id context annotation")
