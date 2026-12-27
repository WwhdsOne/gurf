package checkout

import (
	"example.org/orders"
	"example.org/payments"
)

func Finish() error {
	order := orders.Open()
	order.Flush()
	order.Pending()
	payment := payments.Open()
	_ = payment.Flush()
	payment.Pending()
	payments.Open().Flush()
	return order.Flush()
}
