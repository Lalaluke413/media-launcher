-- Deterministic companion tests without mpv or an extractor.
local hooks, messages = {}, {}
local result, entry = nil, 1
package.preload['mp.utils'] = function()
    return {
        format_json = function(value) return value end,
        parse_json = function(value)
            if value == 'valid' then return {extractor='fixture', title='Title', requested_formats={{format_id='399'},{format_id='251'}}} end
            return nil
        end,
    }
end
mp = {
    add_hook = function(name, priority, callback) hooks[name .. priority] = callback end,
    get_property_native = function() return result end,
    get_property_number = function(name) if name == 'playlist-playing-pos' then return 0 else return entry end end,
    commandv = function(command, target, identifier, record)
        assert(command == 'script-message-to' and target == 'fixture_client')
        assert(identifier == 'media-launcher/observer-v1')
        if record.kind == 'ready' then
            assert(hooks.on_load5 and hooks.on_load30 and hooks.on_load_fail30 and hooks.on_after_end_file30)
        end
        messages[#messages + 1] = record
    end,
}
local file = assert(io.open(arg[1], 'r'))
assert(load("local target = 'fixture_client'\n" .. file:read('*a')))()
file:close()
assert(#messages == 1 and messages[1].kind == 'ready')
local function begin()
    result = nil
    hooks.on_load5()
end
local function finish()
    hooks.on_after_end_file30()
    result = nil -- built-in cleanup at priority 50
    entry = entry + 1
end
begin()
result = {status=0, killed_by_us=false, stdout='valid', stderr='HTTP 403\nhttps://signed.example/?secret=abc\nCookie: secret'}
hooks.on_load30()
hooks.on_load_fail30()
assert(#messages == 2 and messages[2].entry == 1)
assert(messages[2].formats == '399+251' and messages[2].status == 0)
-- Transport preserves diagnostic text; Rust sanitizes before storage/logging.
assert(messages[2].stderr == result.stderr)
assert(messages[2].stdout == nil and messages[2].url == nil)
finish()
assert(#messages == 2)
begin() -- local media: no extraction, no reuse of entry 1
hooks.on_load30()
finish()
assert(#messages == 3 and messages[3].entry == 2 and messages[3].kind == 'extraction-unobserved')
begin()
hooks.on_load30() -- native open failed; yt-dlp runs only on the fallback path
result = {status=1, error_string='init', stdout='invalid', stderr=string.rep('x', 9000)}
hooks.on_load_fail30()
assert(#messages == 4 and messages[4].hook == 'on_load_fail' and messages[4].status == 1)
assert(#messages[4].stderr == 4096 and messages[4].extractor == nil)
finish()
begin()
result = {} -- malformed result is not evidence of extraction
hooks.on_load30()
finish()
assert(messages[5].kind == 'extraction-unobserved')
-- Unexpected stale property on an incompatible build: do not attribute it.
result = {status=0, stdout='valid'}
hooks.on_load5()
hooks.on_load30()
finish()
assert(messages[6].kind == 'extraction-unobserved')
print('Lua companion fixtures passed')
