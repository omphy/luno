-- this entire file was (almost entirely) written by an ai because i am too lazy to write my own tests
 
local passed = 0
local failed = 0
 
-- `passed` and `failed` are upvalues of check, and main is still running,
-- so this also tests writes through an open upvalue being visible to the owner.
local function check(name, got, expected)
    if got == expected then
        passed = passed + 1
    else
        failed = failed + 1
        print("FAIL: " .. name)
        print(got)
        print(expected)
    end
end
 
-- 1. Shared mutable state, independent instances (8 checks)
local function t_counter()
    local function pair()
        local x = 0
        local function inc()
            x = x + 1
            return x
        end
        local function get()
            return x
        end
        return inc, get
    end
 
    local inc_a, get_a = pair()
    check("a: inc", inc_a(), 1)
    check("a: inc again", inc_a(), 2)
    check("a: get shares x with inc", get_a(), 2)
 
    local inc_b, get_b = pair()
    check("b: starts fresh", get_b(), 0)
    check("b: inc", inc_b(), 1)
    check("a: unaffected by b", get_a(), 2)
    check("a: inc after b exists", inc_a(), 3)
    check("b: unaffected by a", get_b(), 1)
end
 
-- 2. Open upvalues while the owner is still running (8 checks)
local function t_open()
    local x = 1
    local function get()
        return x
    end
    local function set(v)
        x = v
    end
 
    check("initial read", get(), 1)
    set(5)
    check("closure write visible to owner", x, 5)
    x = 9
    check("owner write visible to closure", get(), 9)
    x = x + 1
    check("owner arithmetic visible to closure", get(), 10)
 
    local before = function()
        return x
    end
    x = 20
    local after = function()
        return x
    end
    check("closure made before write", before(), 20)
    check("closure made after write", after(), 20)
    set(30)
    check("before sees closure write", before(), 30)
    check("after sees closure write", after(), 30)
end
 
-- 3. Parameters as upvalues (5 checks)
local function t_params()
    local function adder(n)
        return function(x)
            return x + n
        end
    end
    local add5 = adder(5)
    local add10 = adder(10)
    check("add5", add5(1), 6)
    check("add10", add10(1), 11)
    check("add5 again", add5(100), 105)
 
    local function accumulator(total)
        return function(x)
            total = total + x
            return total
        end
    end
    local acc = accumulator(10)
    acc(5)
    check("accumulator after +5", acc(0), 15)
    check("accumulator after +5 again", acc(5), 20)
end
 
-- 4. Upvalues passed through intermediate functions, direct = false (5 checks)
local function t_nested()
    local function build()
        local depth = 0
        local function middle()
            -- middle never touches `depth` itself, only inner does
            local function inner()
                depth = depth + 1
                return depth
            end
            return inner
        end
        local f = middle()
        local g = middle()
        return f, g
    end
 
    local f, g = build()
    check("f", f(), 1)
    check("g shares depth with f", g(), 2)
    check("f again", f(), 3)
 
    local function level1()
        local total = 0
        local function level2()
            local function level3()
                local function level4()
                    total = total + 10
                    return total
                end
                return level4
            end
            return level3()
        end
        return level2()
    end
 
    local deep = level1()
    check("4 level chain", deep(), 10)
    check("4 level chain again", deep(), 20)
end
 
-- 5. Self-recursive local functions capture themselves (4 checks)
local function t_recursion()
    local function fact(n)
        if n <= 1 then
            return 1
        end
        return n * fact(n - 1)
    end
    local function fib(n)
        if n < 2 then
            return n
        end
        return fib(n - 1) + fib(n - 2)
    end
    check("fact 5", fact(5), 120)
    check("fact 10", fact(10), 3628800)
    check("fib 10", fib(10), 55)
    check("fib 15", fib(15), 610)
end
 
-- 6. Mutual recursion, captures a local before it is assigned (4 checks)
local function t_mutual()
    local is_odd
    local function is_even(n)
        if n == 0 then
            return 1
        end
        return is_odd(n - 1)
    end
    is_odd = function(n)
        if n == 0 then
            return 0
        end
        return is_even(n - 1)
    end
    check("even 10", is_even(10), 1)
    check("even 7", is_even(7), 0)
    check("odd 7", is_odd(7), 1)
    check("odd 10", is_odd(10), 0)
end
 
-- 7. Closure invoked from a deep stack, owner still alive (3 checks)
local function t_deep()
    local hits = 0
    local function bump()
        hits = hits + 1
        return hits
    end
    local function descend(n)
        if n == 0 then
            return bump()
        end
        return descend(n - 1)
    end
    check("bump from depth 50", descend(50), 1)
    check("bump from depth 200", descend(200), 2)
    check("owner sees hits", hits, 2)
end
 
-- 8. Several closures, some sharing a variable, some not (6 checks)
local function t_accounts()
    local function account(opening)
        local balance = opening
        local ops = 0
        local function deposit(n)
            balance = balance + n
            ops = ops + 1
        end
        local function withdraw(n)
            balance = balance - n
            ops = ops + 1
        end
        local function get_balance()
            return balance
        end
        local function get_ops()
            return ops
        end
        return deposit, withdraw, get_balance, get_ops
    end
 
    local deposit, withdraw, balance, ops = account(100)
    deposit(50)
    withdraw(30)
    deposit(5)
    check("balance", balance(), 125)
    check("ops", ops(), 3)
 
    local deposit2, withdraw2, balance2, ops2 = account(0)
    deposit2(1)
    check("second account balance", balance2(), 1)
    check("second account ops", ops2(), 1)
    check("first account balance untouched", balance(), 125)
    check("first account ops untouched", ops(), 3)
end
 
-- 9. Closed upvalues must not alias reused stack space (5 checks)
-- make() returns, its frame is truncated, then other calls reuse that region.
-- If the upvalue had been left open it would read the new frame's registers.
local function t_reuse()
    local function make(start)
        local n = start
        return function()
            n = n + 1
            return n
        end
    end
    local function clobber(a, b, c, d, e, f)
        local g = a + b + c
        local h = d + e + f
        local i = g * h
        return i
    end
 
    local a = make(100)
    check("a first", a(), 101)
    local b = make(200)
    check("b first", b(), 201)
    clobber(7, 7, 7, 7, 7, 7)
    check("a second", a(), 102)
    check("b second", b(), 202)
    check("clobber works", clobber(1, 2, 3, 4, 5, 6), 90)
end
 
-- 10. Closures and loops (5 checks)
local function t_loops()
    local count = 0
    local function inc()
        count = count + 1
    end
    for i = 1, 100 do
        inc()
    end
    check("100 increments", count, 100)
 
    local sum = 0
    local function add(n)
        sum = sum + n
    end
    for i = 1, 10 do
        add(i)
    end
    check("sum 1..10", sum, 55)
 
    -- Fresh variable per iteration via a factory call. Each call has its own
    -- frame, so this works with close-on-RET.
    local function make(v)
        return function()
            return v
        end
    end
    local fns = {}
    for i = 1, 3 do
        fns[i] = make(i * 10)
    end
    check("factory fns[1]", fns[1](), 10)
    check("factory fns[2]", fns[2](), 20)
    check("factory fns[3]", fns[3](), 30)
end
 
-- 11. Different value types as upvalues (8 checks)
local function t_values()
    local name = "lua"
    local function greet()
        return "hello " .. name
    end
    check("string upvalue", greet(), "hello lua")
    name = "vm"
    check("string upvalue after write", greet(), "hello vm")
 
    local flag = false
    local function toggle()
        if flag then
            flag = false
        else
            flag = true
        end
        return flag
    end
    check("toggle 1", toggle(), true)
    check("toggle 2", toggle(), false)
    check("toggle 3", toggle(), true)
    check("owner sees flag", flag, true)
 
    local late
    local function read_late()
        return late
    end
    check("unassigned upvalue is nil", read_late(), nil)
    late = 7
    check("assigned later", read_late(), 7)
end
 
-- 12. Functions as upvalues, closures calling closures (3 checks)
local function t_functions()
    local function compose(f, g)
        return function(x)
            local mid = g(x)
            return f(mid)
        end
    end
    local function double(x)
        return x * 2
    end
    local function inc(x)
        return x + 1
    end
    local double_then_inc = compose(inc, double)
    local inc_then_double = compose(double, inc)
    check("double then inc", double_then_inc(5), 11)
    check("inc then double", inc_then_double(5), 12)
 
    local calls = 0
    local function counted(x)
        calls = calls + 1
        return x
    end
    local wrapped = compose(counted, counted)
    wrapped(1)
    wrapped(2)
    check("shared counter through two captured fns", calls, 4)
end

local function t_unused_params()
    local function second(a, b)
        return b
    end
    check("unused first param", second(1, 2), 2)
end

local function t_close_upvals()
    local fns = {}
    for i = 1, 3 do
        local x = i * 10
        fns[i] = function()
            return x
        end
    end
    check("failed to close 1", fns[1](), 10)
    check("failed to close 2", fns[2](), 20)
    check("failed to close 3", fns[3](), 30)
end

t_close_upvals()
t_counter()
t_open()
t_params()
t_nested()
t_recursion()
t_mutual()
t_deep()
t_accounts()
t_reuse()
t_loops()
t_values()
t_functions()
t_unused_params()

assert(failed == 0, "upvalue errors")