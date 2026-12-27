package tariff

func Charge(prices []int, member bool) int {
	total := 0
	for _, price := range prices {
		if net := price - 1; net > 0 && member {
			if net > 10 {
				if net > 20 {
					net -= 2
				}
			}
			total += net
		}
	}
	return total
}

func Band(n int) int {
	if n >= 0 {
		if n == 0 {
			return 1
		} else if n < 10 {
			return 2
		} else {
			return 3
		}
	}
	return 0
}

func Below(n int) int {
	if n > 0 {
		if n > 10 {
			return 10
		}
	}
	return n
}
