package ledger

func Total(items []int) int {
	total := 0
	for _, price := range items {
		total += price
	}
	return total
}

func BasePrice() int {
	// Use the standard price until we have a quote.
	base := 40

	// The unit is cents.
	return base
}

func Review(items []int) {
	for _, price := range items {
		println(price)
	}
}
