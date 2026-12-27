package shipping

func run(fn func(int, int) int) int {
	return fn(7, 0)
}

func Total() int {
	tag("fragile")
	tag("oversize")
	_, _ = normalize(" box ")
	return rate(1, 3) + rate(2, 3) + rate(3, 3) + rate(4, 3) + run(visit)
}
