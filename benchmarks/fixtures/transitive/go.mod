module example.org/checkout

go 1.16

require (
	example.org/orders v1.0.0
	example.org/payments v1.0.0
)

replace (
	example.org/journal v1.9.0 => ./modules/old
	example.org/journal v1.10.0 => ./modules/new
	example.org/orders => ./modules/orders
	example.org/payments => ./modules/payments
)
