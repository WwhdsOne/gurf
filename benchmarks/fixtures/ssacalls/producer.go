package ssacalls

var count int

func pair(n int) (int, int) {
	return n, n + 1
}

func advance(n int) int {
	if n < 0 {
		n = -n
	}
	_, next := pair(n)
	return next
}

func fixed() int { return 7 }

func keep(n int) int { return n }

func update(n int) int {
	count += n
	return count
}
