local c = coroutine.create(function()
    local a = 12
    return a[12]
end)

local a = coroutine.resume(c)
local b = coroutine.resume(c)
assert(a == false, "coroutine error fail")
assert(b == false, "coroutine error fail 2")

local d = coroutine.create(function()
    coroutine.yield(1, 2, 3)
    coroutine.yield(true)
end)

local e, f, g, h = coroutine.resume(d)
assert(e == true, "coroutine == fail")
assert(f == 1, "coroutine == fail 2")
assert(g == 2, "coroutine == fail 3")
assert(h == 3, "coroutine == fail 4")
local i, j = coroutine.resume(d)
assert(i == true, "coroutine == fail 5")
assert(j == true, "coroutine == fail 5")

local k = coroutine.create(function(l, m)
    assert(l == "first", "coroutine arg fail")
    assert(m == "second", "coroutine arg fail 2")
    local val = coroutine.yield("yielded_val")
    assert(val == "injected_val", "coroutine arg fail 3")
    return "done"
end)

local n, o = coroutine.resume(k, "first", "second")
assert(n == true, "coroutine arg fail 4")
assert(o == "yielded_val", "coroutine arg fail 5")
local p, q = coroutine.resume(k, "injected_val")
assert(p == true, "coroutine arg fail 6")
assert(q == "done", "coroutine arg fail 7")