package example

type Signup struct {
	Name   string            `json:"name" validate:"dive"`
	Email  string            `binding:"required_if=Role"`
	Alias  string            `validate:"required_if=Role admin Role guest"`
	Labels map[string]string `validate:"keys,required,endkeys"`
	Role   string
}
