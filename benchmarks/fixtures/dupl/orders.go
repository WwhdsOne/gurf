package ledger

func SumOrders(orders []int) int {
	total := 0
	for _, order := range orders {
		if order > 10 {
			total += order
		}
	}
	return total
}

func FlatFee() int { return 10 }
