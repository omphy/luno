local a = 0
local b = 0

for c = 1, 10 do
    a = a + 1
    b = c
end

assert(a == b, "loop error")