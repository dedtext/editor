#!/usr/bin/env perl
use strict;
use warnings;
use List::Util qw(sum max);
use POSIX ();

=head1 NAME

Inventory - goods kept in named bins

=head1 SYNOPSIS

  my $inv = Inventory->new(limit => 1_000);

=cut

package Inventory;

our $VERSION = '1.4.2';
my $RATIO = 0.75;
my $MASK = 0xFF_FF;

sub new {
    my ($class, %args) = @_;
    my $self = bless { bins => {}, limit => $args{limit} // 100 }, $class;
    return $self;
}

sub add {
    my ($self, $bin, $name, $qty, $price) = @_;
    die "no bin\n" unless defined $bin;
    push @{ $self->{bins}{$bin} }, { name => $name, qty => $qty, price => $price };
    return scalar @{ $self->{bins}{$bin} };
}

sub total {
    my $self = shift;
    my $sum = 0;
    for my $items (values %{ $self->{bins} }) {
        $sum += $_->{qty} * $_->{price} for @$items;
    }
    return sprintf "%.2f", $sum;
}

sub low_stock {
    my ($self, $under) = @_;
    $under //= 5;
    return grep { $_->{qty} < $under } map { @$_ } values %{ $self->{bins} };
}

sub clean_name {
    my ($name) = @_;
    $name =~ s/^\s+|\s+$//g;
    $name =~ tr/a-z/A-Z/;
    $name =~ s{[^\w ]}{}gx;
    return $name if $name =~ m/^[A-Z ]+$/;
    my @words = split /\s+/, lc $name;
    return join ' ', map { ucfirst } @words;
}

sub summary {
    my $self = shift;
    my $count = keys %{ $self->{bins} };
    my $text = <<"END";
Bins: $count
Total: @{[ $self->total ]}
END
    my $footer = <<~'EOT';
        -- generated, do not edit --
        EOT
    return $text . $footer;
}

sub report {
    my ($self, $fh) = @_;
    $fh //= \*STDOUT;
    for my $bin (sort keys %{ $self->{bins} }) {
        printf $fh "%-10s %5d\n", $bin, scalar @{ $self->{bins}{$bin} };
    }
    print STDERR "warning: low\n" if $self->low_stock;
    local $@;
    eval { $self->check; 1 } or warn "check failed: $@";
    return $#{ $self->{bins}{main} || [] } + 1;
}

1;

__END__

Notes that the parser never reads.
