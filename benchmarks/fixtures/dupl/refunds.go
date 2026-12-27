package ledger

func SumRefunds(refunds []int) int {
	balance := 0
	for _, refund := range refunds {
		if refund < 30 {
			balance -= refund
		}
	}
	return balance
}
