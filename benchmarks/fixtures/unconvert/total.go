package rates

func Total() Cents {
	var sum Cents
	for _, item := range Stock() {
		price := item.Price
		sum += Cents(price)
	}
	return Cents(sum)
}

func Size(data []byte) int {
	count := Count(len(data))
	return int(count)
}

func Years(v int) int {
	const limit = 365
	return int(v) / int(limit)
}

func Legacy(v byte) uint8 {
	return uint8(v) //nolint:unconvert
}
