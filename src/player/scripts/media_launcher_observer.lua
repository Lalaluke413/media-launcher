-- target is supplied by the host, using mpv_client_name(), before this chunk.
local utils = require 'mp.utils'
local property = 'user-data/mpv/ytdl/json-subprocess-result'
local entry, sent, stale
local function send(record)
    record.version = 1
    record.entry = entry
    mp.commandv('script-message-to', target, 'media-launcher/observer-v1', utils.format_json(record))
end
-- Drop whole sensitive lines; never transmit raw stdout or arbitrary headers.
local function safe(value, limit)
    if type(value) ~= 'string' then return nil end
    local lines = {}
    for line in value:sub(1, 8192):gmatch('[^\r\n]+') do
        local lower = line:lower()
        if lower:find('://', 1, true) or lower:find('cookie', 1, true)
            or lower:find('authorization', 1, true) or lower:find('header', 1, true)
            or lower:find('token', 1, true) or lower:find('signature', 1, true) then
            lines[#lines + 1] = '[redacted]'
        else
            lines[#lines + 1] = line:gsub('%c', ' ')
        end
    end
    local text = table.concat(lines, ' ')
    local last = math.min(#text, limit)
    -- Do not cut a UTF-8 sequence at the output boundary.
    while last > 0 and text:byte(last + 1) and text:byte(last + 1) >= 128
        and text:byte(last + 1) < 192 do last = last - 1 end
    return text:sub(1, last)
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
    record.error = safe(result.error_string, 256)
    record.stderr = safe(result.stderr, 1024)
    local json = type(result.stdout) == 'string' and #result.stdout <= 4 * 1024 * 1024
        and utils.parse_json(result.stdout) or nil
    if type(json) == 'table' then
        record.extractor = safe(json.extractor, 128)
        record.title = safe(json.title, 256)
        record.formats = safe(json.format_id, 128)
        if not record.formats then
            local selected = json.requested_formats or json.requested_downloads
            if type(selected) == 'table' then
                local ids = {}
                for i = 1, math.min(#selected, 16) do
                    if type(selected[i]) == 'table' then
                        local id = safe(selected[i].format_id, 64)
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
