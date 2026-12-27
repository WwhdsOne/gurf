package example

type Example struct {
	Items []string          `validate:"dive,dive"`
	Title string            "binding:\"excluded_unless=Role\""
	Name  string            `validate:"required_if=Role ''"`
	More  string            `validate:"excluded_if=Role admin Role guest"`
	Role  string            `validate:"required_if=Name a0x2Cb0x7Cc=d"`
	Data  map[string]string `validate:"each,keys,required,endkeys"`
}
