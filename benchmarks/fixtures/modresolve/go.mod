module example.org/ledger

go 1.26.0

require (
	example.org/legacy v1.5.0
	example.org/next v1.0.0
)

replace (
	example.org/legacy v1.5.0 => ./local/legacy
	example.org/next => ./local/next
)
