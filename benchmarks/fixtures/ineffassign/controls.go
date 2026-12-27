package quote

func Carry(start int, amounts []int, reset bool) int {
	total := start
	if reset {
		total = 0
	}
	for _, amount := range amounts {
		total += amount
	}
	return total
}

func Watch(balance int) func() int {
	current := balance
	read := func() int { return current }
	current++
	return read
}

func Probe() int {
	phase := 1 //nolint:ineffassign // Keep the initial phase visible in a debugger.
	phase = 2
	return phase
}
