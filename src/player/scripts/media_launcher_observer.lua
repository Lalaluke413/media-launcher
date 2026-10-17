-- target is supplied by the host, using mpv_client_name(), before this chunk.
local utils = require 'mp.utils'
local property = 'user-data/mpv/ytdl/json-subprocess-result'
local entry, sent, stale
local function send(record)
    record.version = 1
    record.entry = entry
    mp.commandv('script-message-to', target, 'media-launcher/observer-v1', utils.format_json(record))
end
-- Bound transport only. Rust is the shared sanitization boundary before any
-- observation is stored, logged, interpreted, or displayed. Preserve newlines
-- and error tails here; dropping URL-bearing lines would lose HTTP evidence.
local function bounded(value, limit)
    if type(value) ~= 'string' then return nil end
    local last = math.min(#value, limit)
    while last > 0 and value:byte(last + 1) and value:byte(last + 1) >= 128
        and value:byte(last + 1) < 192 do last = last - 1 end
    return value:sub(1, last)
end
mp.add_hook('on_load', 5, function()
    local pos = mp.get_property_number('playlist-playing-pos', -1)
    entry = mp.get_property_number('playlist/' .. pos .. '/id')
    sent = false
    -- Conservatively reject an unchanged leftover result on incompatible mpv builds.
    stale = mp.get_property_native(property) ~= nil
end)
local function capture(hook)
    if sent or not entry then return end
    local result = mp.get_property_native(property)
    if stale or type(result) ~= 'table' then return end
    if type(result.status) ~= 'number' and type(result.error_string) ~= 'string'
        and type(result.killed_by_us) ~= 'boolean' then return end
    sent = true
    local record = {kind = 'extraction', hook = hook}
    if type(result.status) == 'number' then record.status = result.status end
    if type(result.killed_by_us) == 'boolean' then record.killed = result.killed_by_us end
    record.error = bounded(result.error_string, 256)
    record.stderr = bounded(result.stderr, 4096)
    local json = type(result.stdout) == 'string' and #result.stdout <= 4 * 1024 * 1024
        and utils.parse_json(result.stdout) or nil
    if type(json) == 'table' then
        record.extractor = bounded(json.extractor, 128)
        record.title = bounded(json.title, 256)
        record.formats = bounded(json.format_id, 128)
        if not record.formats then
            local selected = json.requested_formats or json.requested_downloads
            if type(selected) == 'table' then
                local ids = {}
                for i = 1, math.min(#selected, 16) do
                    if type(selected[i]) == 'table' then
                        local id = bounded(selected[i].format_id, 64)
                        if id then ids[#ids + 1] = id end
                    end
                end
                record.formats = table.concat(ids, '+')
            end
        end
    end
    send(record)
end
mp.add_hook('on_load', 30, function() capture('on_load') end)
mp.add_hook('on_load_fail', 30, function() capture('on_load_fail') end)
mp.add_hook('on_after_end_file', 30, function()
    if entry and not sent then send({kind = 'extraction-unobserved'}) end
    entry, sent, stale = nil, false, nil
end)
-- Sent only after every hook has been registered.
send({kind = 'ready'})
