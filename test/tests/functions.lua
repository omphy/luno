local function a()
    return function()
        return 19
    end
end

assert(a == a, "function == fail")
assert(a() ~= a(), "function ~= fail") -- until closure caching is implemented this should succeed
assert(a()() == a()(), "inner function == fail")
assert(a()() == 19, "inner function == fail 2")
assert(a()() ~= false, "inner function ~= fail")

DEPTH = 0

local function b(self)
    DEPTH = DEPTH + 1
    if DEPTH == 20 then
        return "depth hit"
    end
    return self(self)
end

assert(b(b) == "depth hit", "")