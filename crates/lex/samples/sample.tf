# A web server behind a load balancer, with its settings in variables.
terraform {
  required_version = ">= 1.6.0"
  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "~> 5.0"
    }
  }
}

variable "instance_count" {
  type        = number
  default     = 2
  description = "How many servers run — at least one ☕"
}

locals {
  name   = "web-${var.environment}"
  ports  = [80, 443, 8080]
  ratio  = 0.75
  scaled = 1.5e3
  tags   = { for k, v in var.tags : k => upper(v) if v != null }
}

/* The servers, one for each count,
   spread across zones. */
resource "aws_instance" "web" {
  count         = var.instance_count
  ami           = data.aws_ami.ubuntu.id
  instance_type = count.index == 0 ? "t3.large" : "t3.small"
  monitoring    = true

  user_data = <<-EOT
    echo "server ${count.index} of ${var.instance_count}"
  EOT

  tags = merge(local.tags, {
    Name = "${local.name}-${count.index}" // the name in the console
  })
}

output "addresses" {
  value = aws_instance.web[*].private_ip
}
