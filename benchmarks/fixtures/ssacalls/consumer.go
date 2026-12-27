package ssacalls

func swap(n int) (int, int) {
	a, b := pair(n)
	return b, a
}

func relay(n int) (int, int) {
	return swap(n)
}

func apply(n int) int { return update(n) }

func Report(x int) int {
	pair(x)
	advance(x)
	swap(x)
	relay(x)
	keep(x)
	fixed()
	apply(x)
	_ = advance(x)
	_, _ = relay(x)
	_, next := relay(x)
	return next
}
