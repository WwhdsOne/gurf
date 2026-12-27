package rates

// Quote applies a discount according to the number of units in each batch.
func Quote(batches []int, member bool) int {
	total := 0
	for _, n := range batches {
		if n < 1 || (n < 3 && !member) {
			continue
		}
		switch n {
		case 3, 4:
			total += n - 1
		case 5:
			total += 4
		default:
			total += n
		}
	}
	return total
}

func Clamp[T ~int](n T) T {
	if n < 0 {
		return 0
	}
	if n > 100 {
		return 100
	}
	if n == 1 {
		return 2
	}
	return n
}
